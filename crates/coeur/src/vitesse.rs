use crate::echantillon::Echantillon;
use crate::seuils::Seuils;

/// Octets par seconde, positif quand l'espace libre baisse.
///
/// Ne garde que les échantillons d'instant `> maintenant - fenetre_s`.
/// Rend `None` s'il en reste moins de deux, ou si le premier et le dernier
/// sont séparés de moins de 60 s (une mesure isolée ne fait pas une pente).
pub fn debit(echantillons: &[Echantillon], maintenant: u64, fenetre_s: u64) -> Option<f64> {
    // `instant > maintenant - fenetre_s`, écrit sans sous-flux d'entiers :
    // à maintenant=60 avec une fenêtre de 300 s, l'échantillon à 0 est dans la fenêtre.
    let mut fenetre: Vec<&Echantillon> = echantillons
        .iter()
        .filter(|e| e.instant.saturating_add(fenetre_s) > maintenant)
        .collect();
    fenetre.sort_by_key(|e| e.instant);
    if fenetre.len() < 2 {
        return None;
    }
    let premier = fenetre[0];
    let dernier = fenetre[fenetre.len() - 1];
    let ecart_s = dernier.instant - premier.instant;
    if ecart_s < 60 {
        return None;
    }
    Some((premier.libres as f64 - dernier.libres as f64) / ecart_s as f64)
}

/// Secondes avant saturation, calculées sur le plus pessimiste (le plus
/// grand) des deux débits disponibles. `None` si l'espace libre ne baisse
/// pas ou si aucune fenêtre n'a assez de recul.
pub fn temps_restant(echantillons: &[Echantillon], maintenant: u64, s: &Seuils) -> Option<u64> {
    let court = debit(echantillons, maintenant, s.fenetre_courte_s);
    let long = debit(echantillons, maintenant, s.fenetre_longue_s);
    let debit_max = court
        .into_iter()
        .chain(long)
        .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))?;
    if debit_max <= 0.0 {
        return None;
    }
    let dernier = echantillons.iter().max_by_key(|e| e.instant)?;
    Some((dernier.libres as f64 / debit_max) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GIO;
    use crate::echantillon::Echantillon;
    use crate::seuils::Seuils;

    fn ech(instant: u64, libres_gio: u64, rustc: u32) -> Echantillon {
        Echantillon {
            instant,
            libres: libres_gio * GIO,
            total: 1_862 * GIO,
            rustc,
        }
    }

    #[test]
    fn un_disque_stable_n_a_pas_de_temps_restant() {
        let e = vec![ech(0, 400, 0), ech(60, 400, 0), ech(120, 400, 0)];
        assert_eq!(temps_restant(&e, 120, &Seuils::default()), None);
    }

    #[test]
    fn le_debit_est_positif_quand_le_disque_se_remplit() {
        let e = vec![ech(0, 221, 30), ech(60, 218, 30)];
        let d = debit(&e, 60, 300).unwrap();
        assert!((d - 3.0 * GIO as f64 / 60.0).abs() < 1.0);
    }

    #[test]
    fn moins_d_une_minute_de_recul_ne_donne_pas_de_debit() {
        let e = vec![ech(0, 221, 0), ech(30, 220, 0)];
        assert_eq!(debit(&e, 30, 300), None);
    }

    #[test]
    fn un_trou_de_veille_ne_donne_pas_de_debit() {
        let e = vec![ech(0, 400, 0), ech(18_000, 399, 0)];
        assert_eq!(debit(&e, 18_000, 300), None);
    }

    #[test]
    fn le_temps_restant_prend_la_fenetre_la_plus_pessimiste() {
        let mut e = Vec::new();
        let mut t = 0;
        while t <= 3_600 {
            e.push(ech(t, 400, 0));
            t += 60;
        }
        let mut libres = 400;
        let mut t = 3_660;
        while t <= 3_900 {
            libres -= 3;
            e.push(ech(t, libres, 8));
            t += 60;
        }
        let r = temps_restant(&e, 3_900, &Seuils::default()).unwrap();
        assert!((r as i64 - 7_700).abs() <= 1, "restant inattendu : {r}");
    }
}
