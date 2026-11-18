# étiage — plan de construction

> **Pour l'agent qui construit :** SOUS-COMPÉTENCE REQUISE : utiliser
> superpowers:subagent-driven-development (recommandé) ou
> superpowers:executing-plans pour exécuter ce plan tâche par tâche. Les
> étapes sont des cases à cocher (`- [ ]`).

**But :** un démon macOS qui mesure l'espace disque libre, calcule le temps
restant avant saturation, inventorie en lecture seule ce qui est récupérable,
et prévient l'humain (notification macOS) et les agents (MCP et hook).

**Architecture :** un espace de travail Cargo de quatre crates. `coeur` est
pur (aucun accès système) et porte toute la logique de décision ; `sondes`
porte les accès macOS derrière des traits ; `serveur` assemble le démon, le
protocole de la commande et le serveur MCP ; `cli` est le binaire `etiage`.

**Pile :** Rust 1.100.0, édition 2024, `tokio`, `serde`, `serde_json`,
`clap`, `tracing`, `tracing-subscriber`, `libc`, `anyhow`, `rmcp` (SDK MCP
officiel). Rien d'autre sans le justifier dans le message de commit.

**Cahier des charges :** `docs/2026-11-17-cahier-des-charges.md`. À lire en
entier avant la tâche 1 ; ce plan en découle et ne le répète pas.

## Contraintes globales

- Répertoire du projet : `/Users/waxzce/work/tool/etiage`. Le binaire, la
  commande et le dépôt s'écrivent `etiage`, sans accent.
- **étiage ne supprime jamais rien.** Le seul appel de suppression de fichier
  autorisé dans tout le code est la purge de son propre historique, dans
  `crates/sondes/src/historique.rs`.
- Aucun parcours de disque pendant une vague de compilation, sauf demande
  forcée de l'humain.
- Aucun réseau sortant. Les deux ports écoutent sur `127.0.0.1` seulement.
- `CARGO_INCREMENTAL` désactivé pour ce dépôt (`.cargo/config.toml`).
- Test d'abord. Les noms de tests sont des phrases françaises en
  snake_case, sans accent, qui décrivent le comportement.
- Identifiants, commentaires et messages en français. Les commentaires
  disent le pourquoi, pas le quoi.
- Unités : `GIO = 1 << 30` octets. Les instants sont des secondes depuis
  l'époque Unix (`u64`), les durées des secondes (`u64`).
- Gestion de versions : **jj** colocalisé, pas git (`jj git init
  --colocate`, `jj commit -m`, puis `jj bookmark set main -r @-` avant tout
  `jj git push`). Charger la compétence `version-control-with-jj` si elle
  est disponible.
- Chaque message de commit se termine par une ligne `prompt:` résumant la
  consigne qui a produit le changement.
- Avant chaque commit : `scripts/verifier.sh` doit sortir 0.
- Le premier `jj git push` vers
  `git@gitlab.corp.clever-cloud.com:waxzce/etiage.git` est autorisé par
  Quentin ; il a lieu à la fin de la tâche 1.
- Poste cible : macOS, volume `/System/Volumes/Data`. `cargo` et `rustc`
  sont des relais rustup : le `rust-toolchain.toml` du dépôt est honoré.

## Points de vigilance pour la relecture

Cas que le cahier des charges implique sans les nommer. Chacun a son test
dans la tâche indiquée.

1. **Réveil après veille** : un trou de plusieurs heures entre deux
   échantillons ne doit pas produire de débit absurde ni d'alerte (tâche 2).
2. **Historique abîmé** : une ligne tronquée par un arrêt brutal ne doit pas
   empêcher le démon de démarrer (tâche 7).
3. **Racine absente ou illisible** : disque externe débranché, répertoire
   sans droit de lecture, lien symbolique en boucle ; l'inventaire continue
   et marque `partiel` (tâche 8).
4. **Deuxième démon** : un second lancement constate que le port est pris,
   le dit et sort, sans rien casser (tâche 10).
5. **Démon arrêté pendant une session d'agent** : le hook ne dit rien et
   sort 0 ; il ne doit jamais faire échouer une session (tâche 13).

## Arborescence

```
etiage/
  Cargo.toml                    espace de travail
  rust-toolchain.toml           channel = "1.100.0"
  .cargo/config.toml            [build] incremental = false
  .gitlab-ci.yml                trois jobs
  CLAUDE.md                     règles du dépôt (reprend « Contraintes globales »)
  README.md
  scripts/verifier.sh           fmt + clippy + tests, tout l'espace de travail
  donnees/                      points mesurés, un fichier par épisode
  crates/coeur/src/             lib.rs echantillon.rs seuils.rs vitesse.rs
                                niveau.rs moteur.rs inventaire.rs
  crates/coeur/tests/           scenarios.rs
  crates/sondes/src/            lib.rs traits.rs disque.rs processus.rs
                                historique.rs parcours.rs obstacles.rs
                                notification.rs
  crates/serveur/src/           lib.rs config.rs demon.rs protocole.rs mcp.rs
  crates/cli/src/               main.rs commandes.rs hook.rs installer.rs
  crates/cli/tests/             aucune_suppression.rs
```

Noms des paquets : `etiage-coeur`, `etiage-sondes`, `etiage-serveur`,
`etiage` (binaire).

---

### Tâche 1 : squelette, outillage, dépôt

**Fichiers :** tout ce qui est à la racine dans l'arborescence, plus un
`lib.rs` ou `main.rs` vide par crate.

- [ ] **Étape 1 :** `cd /Users/waxzce/work/tool/etiage && jj git init
  --colocate`. Le répertoire contient déjà `docs/`.
- [ ] **Étape 2 :** créer l'espace de travail et les quatre crates.
  `rust-toolchain.toml` : `channel = "1.100.0"`, composants `rustfmt` et
  `clippy`. `.cargo/config.toml` : `[build]` `incremental = false`.
  `.gitignore` : `target/`.
- [ ] **Étape 3 :** `scripts/verifier.sh` exécute, en s'arrêtant à la
  première erreur : `cargo fmt --all --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`.
- [ ] **Étape 4 :** `.gitlab-ci.yml`, trois jobs sur l'image `rust:1.100` :
  `format` (`cargo fmt --all --check`), `clippy` (`cargo clippy -p
  etiage-coeur --all-targets -- -D warnings`), `tests` (`cargo test -p
  etiage-coeur`). La CI tourne sous Linux et ne couvre que `coeur` ; les
  autres crates dépendent de macOS et sont vérifiées par
  `scripts/verifier.sh` sur le poste. Le dire dans un commentaire du fichier.
- [ ] **Étape 5 :** `CLAUDE.md` reprend la section « Contraintes globales ».
- [ ] **Étape 6 :** vérifier. `scripts/verifier.sh` → sort 0.
  `rustc --version` dans le dépôt → `rustc 1.100.0`.
- [ ] **Étape 7 :** commit, puis `jj git remote add origin
  git@gitlab.corp.clever-cloud.com:waxzce/etiage.git`, `jj bookmark set
  main -r @-`, `jj git push`. Vérifier que les trois jobs passent.

---

### Tâche 2 : cœur — échantillons, débit, niveau brut

**Fichiers :** `crates/coeur/src/{lib,echantillon,seuils,vitesse,niveau}.rs`

**Interfaces produites :**

```rust
pub const GIO: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Echantillon { pub instant: u64, pub libres: u64, pub total: u64, pub rustc: u32 }

pub struct Palier { pub libres: u64, pub restant_s: u64 }
pub struct Seuils {
    pub attention: Palier,        // 300 GIO, 43_200 s
    pub alerte: Palier,           // 150 GIO, 10_800 s
    pub critique: Palier,         //  50 GIO,  2_700 s
    pub fenetre_courte_s: u64,    // 300
    pub fenetre_longue_s: u64,    // 3_600
    pub descente_s: u64,          // 600
    pub rappel_alerte: u64,       // 20 GIO
    pub rappel_critique: u64,     //  5 GIO
    pub seuil_vague: u32,         // 4
}
impl Default for Seuils { /* valeurs ci-dessus */ }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Niveau { Ok, Attention, Alerte, Critique }

/// Octets par seconde, positif quand l'espace libre baisse.
pub fn debit(echantillons: &[Echantillon], maintenant: u64, fenetre_s: u64) -> Option<f64>;
/// Secondes avant saturation, sur le plus pessimiste des deux débits.
pub fn temps_restant(echantillons: &[Echantillon], maintenant: u64, s: &Seuils) -> Option<u64>;
pub fn niveau_brut(libres: u64, restant_s: Option<u64>, s: &Seuils) -> Niveau;
```

`Seuils` et `Palier` dérivent `Serialize`/`Deserialize` avec
`#[serde(default)]` : un fichier de configuration partiel est valide.

**Règles que les signatures ne fixent pas :**

- `debit` ne garde que les échantillons d'instant `> maintenant -
  fenetre_s`. Il rend `None` s'il en reste moins de deux, ou si le premier
  et le dernier sont séparés de moins de 60 s. Sinon :
  `(premier.libres - dernier.libres) / (dernier.instant - premier.instant)`,
  calculé en flottant signé.
- `temps_restant` prend le plus grand des deux débits disponibles ; `None`
  si aucun n'est disponible ou si ce maximum est `<= 0`.
- `niveau_brut` rend le pire niveau dont l'un des deux critères est
  franchi : `libres < palier.libres` **ou** `restant_s < palier.restant_s`.

- [ ] **Étape 1 : tests qui échouent** (dans chaque module, `#[cfg(test)]`)

| Test | Assertion |
|---|---|
| `un_disque_stable_n_a_pas_de_temps_restant` | échantillons à `libres` constant → `temps_restant == None` |
| `le_debit_est_positif_quand_le_disque_se_remplit` | 221 GIO puis 218 GIO à 60 s → `debit ≈ 3 GIO / 60` |
| `moins_d_une_minute_de_recul_ne_donne_pas_de_debit` | deux échantillons à 30 s d'écart → `None` |
| `un_trou_de_veille_ne_donne_pas_de_debit` | un échantillon il y a 5 h, un maintenant, fenêtre 300 s → `None` |
| `le_temps_restant_prend_la_fenetre_la_plus_pessimiste` | long plat puis chute de 3 GIO/min sur 5 min → restant calculé sur la chute |
| `le_niveau_est_le_pire_des_deux_criteres` | 400 GIO libres et 2 h restantes → `Alerte` ; 140 GIO et `None` → `Alerte` |
| `les_seuils_par_defaut_sont_ceux_du_cahier_des_charges` | 299 GIO → `Attention`, 149 → `Alerte`, 49 → `Critique`, 301 → `Ok` |

- [ ] **Étape 2 :** `cargo test -p etiage-coeur` → échec de compilation.
- [ ] **Étape 3 :** implémenter les types et les trois fonctions.
- [ ] **Étape 4 :** `cargo test -p etiage-coeur` → 7 tests passent.
- [ ] **Étape 5 :** commit.

---

### Tâche 3 : cœur — moteur de niveaux

**Fichiers :** `crates/coeur/src/moteur.rs`

**Consomme :** tâche 2.

**Interfaces produites :**

```rust
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Evenement {
    Montee { de: Niveau, vers: Niveau },
    Descente { de: Niveau, vers: Niveau },
    Rappel { niveau: Niveau },
}

#[derive(Clone, Debug, Serialize)]
pub struct Etat {
    pub niveau: Niveau, pub depuis: u64,
    pub libres: u64, pub total: u64,
    pub debit_court: Option<f64>, pub debit_long: Option<f64>,
    pub restant_s: Option<u64>,
    pub en_vague: bool, pub rustc: u32,
}

pub struct Moteur { /* privé */ }
impl Moteur {
    pub fn new(seuils: Seuils) -> Self;
    /// Échantillons relus de l'historique au démarrage : nourrit les fenêtres sans émettre.
    pub fn amorcer(&mut self, passes: &[Echantillon]);
    pub fn avancer(&mut self, e: Echantillon) -> Vec<Evenement>;
    pub fn etat(&self) -> Option<Etat>;          // None avant le premier échantillon
    pub fn acquitter(&mut self, jusqu_a: u64);
}
```

**Règles :**

- Le moteur garde les échantillons des `fenetre_longue_s` dernières secondes.
- Niveau initial `Ok`. Une montée est immédiate. Une descente n'a lieu
  qu'après `descente_s` secondes consécutives pendant lesquelles le niveau
  brut est resté strictement inférieur au niveau courant ; elle va alors au
  pire niveau brut observé sur cette période.
- Rappel : à chaque montée, mémoriser `libres`. En `Alerte`, si `libres`
  est descendu de `rappel_alerte` sous cette référence, émettre `Rappel` et
  déplacer la référence ; idem en `Critique` avec `rappel_critique`. Jamais
  de rappel en `Attention`.
- `acquitter(jusqu_a)` supprime les `Rappel` tant que `instant <
  jusqu_a`. Une `Montee` passe toujours et annule l'acquittement.
- `en_vague` : `rustc > seuil_vague` sur les deux derniers échantillons.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `une_montee_est_immediate` | 310 GIO puis 290 GIO → `[Montee { Ok, Attention }]` |
| `un_niveau_ne_redescend_pas_avant_dix_minutes` | en `Attention`, 310 GIO pendant 570 s → aucun événement ; à 600 s → `Descente` |
| `un_aller_retour_autour_d_un_seuil_ne_produit_qu_une_alerte` | 290, 310 pendant 5 min, 290 → une seule `Montee` au total |
| `pas_de_rappel_si_rien_n_empire` | `Alerte` à 140 GIO tenue 48 h → un seul événement |
| `un_rappel_en_alerte_tous_les_vingt_gio_perdus` | 140 → 121 : rien ; → 119 : `Rappel` ; → 100 : rien ; → 99 : `Rappel` |
| `un_rappel_en_critique_tous_les_cinq_gio_perdus` | 45 → 39 : `Rappel` |
| `l_acquittement_fait_taire_les_rappels_mais_pas_une_montee` | acquitté 4 h en `Alerte` : 140 → 110 sans événement ; → 45 : `Montee` |
| `la_vague_demande_deux_echantillons_consecutifs` | `rustc` 30 puis 2 → `false` ; 30 puis 30 → `true` |
| `amorcer_n_emet_rien` | `amorcer` avec des échantillons en `Alerte` puis `etat()` → `None` ; premier `avancer` → `Montee` |

- [ ] **Étape 2 :** exécuter, constater l'échec.
- [ ] **Étape 3 :** implémenter `Moteur`.
- [ ] **Étape 4 :** `cargo test -p etiage-coeur` → tout passe.
- [ ] **Étape 5 :** commit.

---

### Tâche 4 : cœur — scénarios rejoués

**Fichiers :** `donnees/2026-11-12-vague.csv`, `donnees/stable-400.csv`,
`crates/coeur/tests/scenarios.rs`

**Consomme :** `Moteur` (tâche 3).

Les fichiers contiennent les points mesurés (annexe du cahier des charges),
pas des relevés : colonnes `secondes,gio_libres,rustc`, première ligne
d'en-tête. Le test interpole linéairement à un pas de 30 s ; `rustc` garde
la valeur du point précédent. Total fixe : 1 862 GIO.

`2026-11-12-vague.csv` :

```
secondes,gio_libres,rustc
0,221,30
960,173,30
1050,171,8
```

`stable-400.csv` : deux points, `0,400,0` et `86400,400,0`.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `la_vague_du_12_novembre_passe_en_alerte_en_moins_de_cinq_minutes` | une `Montee` vers `Alerte` à un instant `<= 300` |
| `la_vague_du_12_novembre_n_atteint_pas_critique` | aucun événement vers `Critique` |
| `un_disque_stable_a_400_gio_ne_dit_rien_en_24_heures` | zéro événement sur 2 880 échantillons |

- [ ] **Étape 2 :** écrire l'aide `rejouer(chemin) -> Vec<(u64, Evenement)>`
  dans le fichier de test, exécuter. Les trois tests doivent passer sans
  toucher au moteur ; si l'un échoue, c'est un défaut des tâches 2 ou 3 à
  corriger là-bas, pas ici.
- [ ] **Étape 3 :** commit.

---

### Tâche 5 : cœur — inventaire, classement, politique

**Fichiers :** `crates/coeur/src/inventaire.rs`

**Interfaces produites :**

```rust
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Genre { Incremental, Target, CacheOutil }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Obstacle {
    CompilationEnCours,
    ReferenceParUnService { plist: String },
    NonCommite { fichiers: u32 },
    NonPousse { commits: u32 },
    Verrou,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Famille { SansObstacleConnu, Obstacle, Inconnu }

#[derive(Clone, Debug, PartialEq)]
pub enum EtatVcs { SansObjet, Propre, Sale { non_commites: u32, non_pousses: u32 }, Indetermine }

pub struct Faits {
    pub compilation_en_cours: bool,
    pub service: Option<String>,   // chemin du plist qui référence l'élément
    pub vcs: EtatVcs,
    pub verrou: Option<bool>,      // None : ne s'applique pas
}
pub fn classer(f: &Faits) -> (Famille, Vec<Obstacle>);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Element {
    pub chemin: String, pub genre: Genre, pub octets: u64,
    pub derniere_ecriture: u64, pub famille: Famille, pub obstacles: Vec<Obstacle>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Inventaire {
    pub pris_a: u64,               // dernière mesure, complète ou non
    pub complet_a: Option<u64>,    // dernier parcours complet abouti
    pub partiel: bool,
    pub elements: Vec<Element>,    // triés par octets décroissants
}

pub enum Demandeur { Automatique, Agent, Humain { forcer: bool } }
#[derive(Debug, PartialEq)]
pub enum Action { ParcoursComplet, Rafraichissement, Rien }
pub fn decider(d: Demandeur, en_vague: bool,
               age_complet_s: Option<u64>, age_mesure_s: Option<u64>) -> Action;
```

**Règles :**

- `classer` : tout obstacle établi donne `Famille::Obstacle` avec la liste
  complète. Sinon, `EtatVcs::Indetermine` donne `Inconnu`. Sinon
  `SansObstacleConnu`.
- `decider` :
  - `Humain { forcer: true }` → `ParcoursComplet`, même en vague.
  - `Humain { forcer: false }` et `Automatique` → `ParcoursComplet` si hors
    vague et (`age_complet_s` vaut `None` ou `>= 3600`) ; sinon
    `Rafraichissement` si `age_mesure_s` vaut `None` ou `>= 900` ; sinon
    `Rien`.
  - `Agent` → `Rafraichissement` si `age_mesure_s` vaut `None` ou `>= 900` ;
    sinon `Rien`. Jamais de parcours complet.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `un_etat_vcs_indetermine_n_est_jamais_sans_obstacle` | → `Inconnu` |
| `une_compilation_en_cours_est_un_obstacle` | → `Obstacle`, `[CompilationEnCours]` |
| `tous_les_obstacles_sont_listes` | compilation + service + sale → trois ou quatre obstacles |
| `un_depot_propre_sans_rien_d_autre_est_sans_obstacle_connu` | → `SansObstacleConnu`, liste vide |
| `pas_de_parcours_complet_pendant_une_vague` | `Automatique`, vague, jamais mesuré → `Rafraichissement` |
| `l_humain_peut_forcer_un_parcours_en_pleine_vague` | → `ParcoursComplet` |
| `vingt_agents_ne_lancent_qu_une_mesure` | `Agent`, mesure vieille de 60 s → `Rien` |
| `un_agent_ne_declenche_jamais_de_parcours_complet` | `Agent`, hors vague, jamais mesuré → `Rafraichissement` |
| `un_parcours_complet_par_heure_au_plus` | `Automatique`, hors vague, complet vieux de 3 599 s → pas `ParcoursComplet` |

- [ ] **Étapes 2 à 5 :** échec constaté, implémentation, tests verts, commit.

---

### Tâche 6 : sondes — disque, processus, horloge, notification

**Fichiers :** `crates/sondes/src/{lib,traits,disque,processus,notification}.rs`

**Interfaces produites :**

```rust
pub struct Mesure { pub libres: u64, pub total: u64 }
pub trait SondeDisque: Send + Sync { fn mesurer(&self) -> std::io::Result<Mesure>; }
pub trait SondeProcessus: Send + Sync {
    fn rustc(&self) -> u32;
    /// Répertoires de travail des processus `cargo` et `rustc`.
    fn repertoires_de_compilation(&self) -> Vec<PathBuf>;
    fn charge(&self) -> f64;       // moyenne sur 1 minute
}
pub trait Horloge: Send + Sync { fn maintenant(&self) -> u64; }
pub trait Notifieur: Send + Sync { fn notifier(&self, titre: &str, corps: &str); }

pub struct DisqueStatfs { /* chemin du volume */ }   impl DisqueStatfs { pub fn new(chemin: PathBuf) -> Self }
pub struct ProcessusMac;   pub struct HorlogeSysteme;   pub struct NotifieurMac;
```

**Choix fixés :**

- `DisqueStatfs` : `libc::statfs`. `libres = f_bavail * f_bsize` (ce que
  `df` affiche en « Avail »), `total = f_blocks * f_bsize`.
- `ProcessusMac` : `libc::proc_listallpids`, `proc_name` pour le nom,
  `proc_pidinfo` avec `PROC_PIDVNODEPATHINFO` pour le répertoire de
  travail. Aucun appel à `ps` ni `lsof`. Un processus qui disparaît entre
  deux appels est ignoré.
- `charge` : `libc::getloadavg`.
- `NotifieurMac` : le constructeur choisit le moyen (cahier des charges
  §10). Une notification qui échoue est journalisée, jamais propagée.

- [ ] **Étape 1 : tests qui échouent** (tests d'intégration sur le poste)

| Test | Assertion |
|---|---|
| `le_volume_de_donnees_a_de_l_espace` | `/System/Volumes/Data` : `0 < libres < total` |
| `un_volume_inexistant_rend_une_erreur` | `/Volumes/nexiste-pas` → `Err` |
| `mon_propre_repertoire_de_travail_est_lisible` | lancer `sleep 30` nommé `rustc` (copie du binaire dans un répertoire temporaire) avec un cwd connu → `rustc() >= 1` et le cwd est dans la liste |

- [ ] **Étapes 2 à 5 :** échec, implémentation, `cargo test -p
  etiage-sondes` vert, commit.

---

### Tâche 7 : sondes — historique

**Fichiers :** `crates/sondes/src/historique.rs`

**Interfaces produites :**

```rust
pub struct Historique { /* dossier */ }
impl Historique {
    pub fn new(dossier: PathBuf) -> Self;
    pub fn ajouter(&self, e: &Echantillon) -> std::io::Result<()>;
    pub fn lire_depuis(&self, instant: u64) -> Vec<Echantillon>;
    /// Supprime les fichiers de plus de 30 jours. Rend le nombre supprimé.
    pub fn purger(&self, maintenant: u64) -> std::io::Result<u32>;
}
```

Un fichier par jour UTC, `echantillons-AAAA-MM-JJ.jsonl`, une ligne JSON
par échantillon, en ajout seul. `purger` ne touche que les fichiers dont le
nom correspond exactement à ce motif. C'est le **seul** endroit du projet
qui supprime un fichier.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `ce_qui_est_ecrit_se_relit` | trois ajouts → `lire_depuis(0)` les rend dans l'ordre |
| `une_ligne_tronquee_est_ignoree` | fichier terminé par `{"instant":17` → les lignes saines sont rendues, pas d'erreur |
| `la_purge_ne_touche_que_ses_propres_fichiers` | dossier contenant un vieux `echantillons-2026-01-01.jsonl` et un `notes.txt` aussi vieux → 1 supprimé, `notes.txt` présent |
| `la_purge_garde_trente_jours` | fichier de 29 jours gardé, de 31 jours supprimé |
| `un_dossier_absent_est_cree_a_l_ecriture` | `ajouter` dans un dossier inexistant → `Ok` |

- [ ] **Étapes 2 à 5 :** échec, implémentation, tests verts, commit.

---

### Tâche 8 : sondes — parcours et mesure des tailles

**Fichiers :** `crates/sondes/src/parcours.rs`

**Interfaces produites :**

```rust
pub struct Trouve { pub chemin: PathBuf, pub genre: Genre, pub projet: Option<PathBuf> }
pub struct Parcours { pub trouves: Vec<Trouve>, pub partiel: bool }

/// Découvre les répertoires de build sous les racines, plus les caches d'outils.
pub fn parcours_complet(racines: &[PathBuf], domicile: &Path, annuler: &AtomicBool) -> Parcours;
/// Blocs alloués et dernière écriture. None si le chemin a disparu ou si annulé.
pub fn mesurer(chemin: &Path, exclure: &[PathBuf], annuler: &AtomicBool) -> Option<(u64, u64)>;
```

**Règles :**

- Ne jamais suivre un lien symbolique ; ne jamais changer de volume
  (comparer `st_dev` à celui de la racine).
- Ne pas descendre dans `node_modules`, `.git`, `.jj`.
- Un répertoire nommé `target` est un `Target` s'il contient
  `CACHEDIR.TAG` ou si son parent contient `Cargo.toml`. `projet` est son
  parent. On ne descend pas plus loin, sauf pour y chercher les
  `incremental`.
- Sous un `Target`, tout répertoire `incremental` situé à
  `{debug,release}/incremental` ou `*/{debug,release}/incremental` ou
  `*/*/{debug,release}/incremental` est un `Incremental`, de même `projet`.
- Un répertoire `incremental` hors de ces positions n'est pas retenu (cas
  réel : `android/app/build/intermediates/incremental`).
- La taille d'un `Target` exclut ses `Incremental` (paramètre `exclure`),
  pour ne rien compter deux fois.
- Taille : somme de `st_blocks * 512`. C'est une borne haute.
- Caches d'outils, s'ils existent, `projet = None` : `.cache/uv`,
  `.cargo/registry`, `Library/Caches/Homebrew`, `.npm`,
  `.bun/install/cache`, `Library/Developer/Xcode/DerivedData`, relatifs à
  `domicile`.
- Une racine absente, un répertoire illisible : on continue, `partiel =
  true`.

- [ ] **Étape 1 : tests qui échouent** (arborescences créées dans un
  répertoire temporaire)

| Test | Assertion |
|---|---|
| `un_target_cargo_et_son_incremental_sont_trouves` | `p/Cargo.toml`, `p/target/debug/incremental/x` → un `Target` et un `Incremental`, `projet == p` |
| `un_incremental_de_build_android_n_est_pas_retenu` | `p/android/app/build/intermediates/incremental` → rien |
| `un_dossier_target_sans_cargo_n_est_pas_retenu` | `photos/target/` sans `Cargo.toml` ni `CACHEDIR.TAG` → rien |
| `la_taille_d_un_target_exclut_son_incremental` | 1 Mio dans `incremental`, 2 Mio ailleurs → `Target` ≈ 2 Mio |
| `une_racine_absente_marque_le_parcours_partiel` | racine inexistante + racine saine → trouvés de la saine, `partiel == true` |
| `un_lien_symbolique_en_boucle_ne_bloque_pas` | `a/boucle -> a` → le parcours se termine |
| `un_repertoire_illisible_est_saute` | `chmod 000` → `partiel == true`, pas de panique |
| `l_annulation_arrete_le_parcours` | `annuler` déjà à `true` → retour immédiat |

- [ ] **Étapes 2 à 5 :** échec, implémentation, tests verts, commit.

---

### Tâche 9 : sondes — obstacles

**Fichiers :** `crates/sondes/src/obstacles.rs`

**Consomme :** `Faits`, `EtatVcs` (tâche 5), `Trouve` (tâche 8).

**Interfaces produites :**

```rust
pub struct Service { pub plist: PathBuf, pub chemins: Vec<PathBuf> }
/// LaunchAgents de l'utilisateur, LaunchAgents et LaunchDaemons du système.
pub fn services(domicile: &Path) -> Vec<Service>;
pub fn etat_vcs(projet: &Path) -> EtatVcs;
pub fn verrou_tenu(fichier_verrou: &Path) -> Option<bool>;
pub struct Contexte { pub compilations: Vec<PathBuf>, pub services: Vec<Service> }
pub fn faits(t: &Trouve, ctx: &Contexte) -> Faits;
```

**Règles :**

- `services` : lire chaque `.plist` par `plutil -convert json -o - <fichier>`
  (gère les plists binaires), retenir `Program` et les éléments de
  `ProgramArguments` qui sont des chemins absolus. Un plist illisible est
  ignoré.
- `etat_vcs`, dans l'ordre :
  1. ni `.git` ni `.jj` dans `projet` (répertoire ou fichier) → `SansObjet` ;
  2. `.git` présent (worktree ou dépôt, colocalisé ou non) :
     `git -C <projet> status --porcelain` pour les fichiers non commités,
     `git -C <projet> rev-list --count HEAD --not --remotes` pour les
     commits qu'aucune référence distante ne contient ;
  3. `.jj` seul : `jj -R <projet> diff --summary` et `jj -R <projet> log
     --no-graph -r 'remote_bookmarks()..@' -T 'commit_id ++ "\n"'` ;
  4. toute commande qui échoue ou dépasse 10 s → `Indetermine`.
  Les deux compteurs à zéro → `Propre`, sinon `Sale`.
- `verrou_tenu` : `flock(LOCK_EX | LOCK_NB)` puis relâchement immédiat.
  Fichier absent → `None`. Ne s'applique qu'au cache `uv`
  (`.cache/uv/.lock`).
- `faits` : `compilation_en_cours` si un répertoire de `ctx.compilations`
  est `projet` ou un de ses descendants ; `service` si un chemin d'un
  service est sous `t.chemin`. Pour un `CacheOutil` : `vcs = SansObjet`.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `un_plist_qui_lance_un_binaire_sous_target_est_un_obstacle` | plist temporaire pointant vers `p/target/release/d` → `faits(...).service == Some(plist)` |
| `un_projet_ou_cargo_tourne_est_en_compilation` | `ctx.compilations = [p/crates/x]` → `compilation_en_cours` |
| `un_depot_git_avec_un_fichier_modifie_est_sale` | `git init`, commit, modification → `Sale { non_commites: 1, .. }` |
| `un_commit_jamais_pousse_est_compte` | dépôt + distant local nu, un commit poussé, un commit non poussé → `non_pousses == 1` |
| `un_depot_pousse_et_propre_est_propre` | → `Propre` |
| `un_repertoire_sans_depot_est_sans_objet` | → `SansObjet` |
| `un_depot_git_casse_est_indetermine` | `.git` contenant un fichier vide → `Indetermine` |
| `un_verrou_tenu_par_un_autre_processus_est_vu` | processus enfant qui tient `flock` → `Some(true)` ; relâché → `Some(false)` |

- [ ] **Étapes 2 à 5 :** échec, implémentation, tests verts, commit.

---

### Tâche 10 : serveur — démon, configuration, protocole de la commande

**Fichiers :** `crates/serveur/src/{lib,config,demon,protocole}.rs`

**Consomme :** tout `coeur`, tous les traits et fonctions de `sondes`.

**Interfaces produites :**

```rust
#[derive(Deserialize)] #[serde(default)]
pub struct Config {
    pub volume: PathBuf,          // /System/Volumes/Data
    pub racines: Vec<PathBuf>,    // [~/work]
    pub seuils: Seuils,
    pub periode_s: u64,           // 30
    pub port_mcp: u16,            // 47113
    pub port_cli: u16,            // 47114
    pub charge_max: f64,          // 60.0
}
impl Config { pub fn charger(dossier: &Path) -> anyhow::Result<Config> }  // config.json, absent = défauts

pub struct Sondes {
    pub disque: Arc<dyn SondeDisque>, pub processus: Arc<dyn SondeProcessus>,
    pub horloge: Arc<dyn Horloge>, pub notifieur: Arc<dyn Notifieur>,
}
pub struct Demon { /* privé */ }
impl Demon {
    pub fn new(config: Config, sondes: Sondes, dossier: PathBuf) -> Self;
    /// Un tour : mesure, moteur, historique, notifications, inventaire si dû.
    pub async fn tour(&self) -> Vec<Evenement>;
    pub fn etat(&self) -> Option<Etat>;
    pub fn inventaire(&self) -> Inventaire;
    pub async fn demander_inventaire(&self, d: Demandeur) -> Action;
    pub fn historique(&self, depuis: u64) -> Vec<Echantillon>;
    pub fn acquitter(&self, pendant_s: u64);
    /// Boucle : un tour toutes les `periode_s`, écoute du port de la commande.
    pub async fn servir(self: Arc<Self>) -> anyhow::Result<()>;
}
```

Dossier de données : `~/Library/Application Support/etiage/`.

**Protocole de la commande** (TCP `127.0.0.1:port_cli`, une ligne JSON
dans chaque sens, puis fermeture) :

| Requête | Réponse |
|---|---|
| `{"commande":"etat"}` | `{"etat": Etat ou null, "plus_gros": [Element; ≤3]}` |
| `{"commande":"inventaire","forcer":bool}` | `{"action":"...","inventaire": Inventaire}` |
| `{"commande":"historique","depuis_s":u64}` | `{"echantillons":[...]}` |
| `{"commande":"acquitter","pendant_s":u64}` | `{"jusqu_a":u64}` |

**Règles :**

- Au démarrage : relire l'historique des `fenetre_longue_s` dernières
  secondes et `amorcer` le moteur ; purger l'historique.
- Si `port_cli` est déjà pris : écrire « etiage : un démon tourne déjà sur
  le port N » sur la sortie d'erreur et sortir avec le code 1.
- Une mesure disque en erreur est journalisée ; le tour est sauté, le démon
  continue.
- Inventaire automatique : au démarrage, à chaque `Montee`, puis toutes les
  3 600 s tant que le niveau est au moins `Attention`. Il tourne dans une
  tâche bloquante séparée, en priorité basse
  (`pthread_set_qos_class_self_np(QOS_CLASS_BACKGROUND)`). Entre deux
  répertoires, si `charge() > charge_max`, il attend 30 s ; après 10 minutes
  d'attente cumulée il s'arrête et marque `partiel`.
- Un seul inventaire à la fois ; une demande pendant qu'un autre tourne
  rend `Action::Rien`.
- Un rafraîchissement remesure les éléments de l'index et recalcule leurs
  `Faits` ; il retire de l'index ceux dont le chemin a disparu.
- L'index est sauvegardé dans `inventaire.json` (écrasement) et relu au
  démarrage.
- Notification, à chaque `Montee` et `Rappel` (jamais pour une `Descente`).
  Titre : `Disque : attention`, `Disque : alerte` ou `Disque : critique`.
  Corps : `148 Gio libres, environ 2 h 10 restantes. Plus gros poste :
  clever-ai-code-gen/integration (101 Gio).` ; sans temps restant :
  `148 Gio libres.` ; sans inventaire : pas de seconde phrase.

- [ ] **Étape 1 : tests qui échouent** (doubles des quatre traits écrits
  dans `crates/serveur/tests/`, horloge pilotée à la main)

| Test | Assertion |
|---|---|
| `une_montee_envoie_une_notification` | disque double à 290 GIO → une notification, titre `Disque : attention` |
| `une_descente_n_envoie_pas_de_notification` | montée puis 11 min à 310 GIO → une seule notification au total |
| `chaque_tour_ecrit_un_echantillon` | trois tours → trois lignes dans l'historique |
| `une_erreur_de_mesure_ne_tue_pas_le_demon` | disque double en erreur puis sain → le second tour rend un état |
| `le_demon_reprend_ses_fenetres_au_redemarrage` | historique pré-rempli avec une chute → premier tour : `debit_court` est `Some` |
| `le_protocole_etat_repond_en_json` | connexion TCP, requête `etat` → champ `etat.niveau` présent |
| `l_etat_repond_en_moins_de_50_ms_pendant_un_inventaire` | inventaire double bloqué en cours → réponse `etat` sous 50 ms |
| `un_second_demon_refuse_de_demarrer` | deux `servir` sur le même port → le second rend une erreur |
| `la_notification_nomme_le_plus_gros_poste` | inventaire double avec un élément de 101 GIO → son nom dans le corps |
| `pas_d_inventaire_complet_en_vague` | `rustc` double à 30 → après une `Montee`, aucun appel à `parcours_complet` |

- [ ] **Étapes 2 à 5 :** échec, implémentation, `cargo test -p
  etiage-serveur` vert, commit.

---

### Tâche 11 : serveur — MCP

**Fichiers :** `crates/serveur/src/mcp.rs`, `docs/essai-notifications-mcp.md`

**Consomme :** `Demon` (tâche 10).

Serveur MCP en HTTP (transport « streamable HTTP » de `rmcp`) sur
`127.0.0.1:port_mcp`, chemin `/mcp`, lancé par `Demon::servir`. Lire la
documentation de la version de `rmcp` installée avant d'écrire : ce plan
fixe le contrat, pas l'API du SDK.

| Outil | Paramètres | Rend |
|---|---|---|
| `disque_etat` | aucun | `Etat` + `plus_gros` (≤3 `Element`) + `age_inventaire_s` |
| `disque_recuperable` | `relancer: bool` (défaut `false`) | `Inventaire` + `action` ; `relancer` appelle `demander_inventaire(Demandeur::Agent)` |
| `disque_historique` | `heures: u32` (défaut 24, max 720) | au plus 200 points `{instant, libres_min}` par tranches égales |

La description de `disque_recuperable` dit : « Inventaire en lecture seule.
Les tailles sont des bornes hautes. etiage ne supprime rien : un élément
`sans_obstacle_connu` n'est pas une autorisation de suppression. »

Ressource `etiage://etat` : le même contenu que `disque_etat`, avec
notification de mise à jour aux abonnés à chaque `Montee` et `Descente`.

- [ ] **Étape 1 : tests qui échouent** (client `rmcp` contre un démon à
  sondes doubles)

| Test | Assertion |
|---|---|
| `les_trois_outils_sont_listes` | `tools/list` → exactement les trois noms |
| `disque_etat_rend_le_niveau_et_les_plus_gros_postes` | niveau présent, `plus_gros.len() <= 3` |
| `relancer_ne_declenche_qu_un_rafraichissement_par_quart_d_heure` | deux appels `relancer: true` à 60 s → `rafraichissement` puis `rien` |
| `l_historique_est_borne_a_200_points` | 2 880 échantillons → `<= 200` points |
| `la_ressource_etat_est_lisible` | `resources/read etiage://etat` → même niveau que l'outil |

- [ ] **Étapes 2 à 4 :** échec, implémentation, tests verts.
- [ ] **Étape 5 : essai des notifications.** Lancer le démon, le déclarer
  dans une session Claude Code jetable (`claude mcp add --transport http
  etiage http://127.0.0.1:47113/mcp`), provoquer un changement de niveau
  avec un fichier de configuration aux seuils très hauts, et observer si le
  modèle reçoit quelque chose sans rien demander. Écrire le résultat en dix
  lignes dans `docs/essai-notifications-mcp.md` : ce qui a été fait, ce qui
  a été observé, la conclusion. Le résultat ne change pas ce plan : le hook
  (tâche 13) porte l'alerte dans tous les cas.
- [ ] **Étape 6 :** commit.

---

### Tâche 12 : commande — état, inventaire, historique, acquittement

**Fichiers :** `crates/cli/src/{main,commandes}.rs`

**Consomme :** protocole de la tâche 10, `Config` pour le port.

| Commande | Effet |
|---|---|
| `etiage daemon` | lance `Demon::servir` avec les sondes réelles |
| `etiage status [--json]` | une ligne d'état ; code de sortie par niveau |
| `etiage inventaire [--forcer] [--json]` | tableau : taille, âge, famille, obstacles, chemin |
| `etiage historique [--depuis 24h] [--json]` | points de l'historique |
| `etiage acquitter --pendant 4h` | fait taire les rappels |

Codes de sortie de `status` : 0 `ok`, 1 `attention`, 2 `alerte`,
3 `critique`, 4 démon injoignable. Démon injoignable : message « etiage :
le démon ne répond pas sur le port N » sur la sortie d'erreur.

Ligne de `status` : `alerte — 148 Gio libres sur 1 862 (92 %), environ
2 h 10 avant saturation, vague en cours (30 rustc)`. Les durées
s'écrivent `45 min`, `2 h 10`, `3 j 4 h` ; les tailles en Gio entiers.

Les durées en argument acceptent `30min`, `4h`, `2j`.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `status_sort_avec_le_code_du_niveau` | démon double en `Alerte` → code 2 |
| `status_sans_demon_sort_4` | port fermé → code 4, message sur stderr |
| `status_json_est_du_json` | `--json` → se désérialise, champ `niveau` |
| `les_durees_se_lisent_en_francais` | 7 800 s → `2 h 10` ; 2 700 → `45 min` ; 273 600 → `3 j 4 h` |
| `les_durees_en_argument_sont_comprises` | `4h` → 14 400 ; `30min` → 1 800 ; `2j` → 172 800 ; `bof` → erreur |
| `l_inventaire_affiche_la_raison_de_l_obstacle` | élément `CompilationEnCours` → le mot « compilation » dans la ligne |

- [ ] **Étapes 2 à 5 :** échec, implémentation, tests verts, commit.

---

### Tâche 13 : commande — hook pour Claude Code

**Fichiers :** `crates/cli/src/hook.rs`

`etiage hook claude-code` est fait pour être déclaré sur les événements
`SessionStart` et `UserPromptSubmit` de Claude Code. Il lit sur l'entrée
standard le JSON du harnais (champs `session_id` et `hook_event_name`),
interroge le démon, et écrit du texte sur la sortie standard seulement s'il
a quelque chose à dire. **Vérifier dans la documentation des hooks de
Claude Code**, au moment de construire, que la sortie standard d'un hook de
ces deux événements est bien ajoutée au contexte du modèle, et adapter le
format si ce n'est plus le cas.

**Règles :**

- Il sort **toujours** avec le code 0 et n'écrit jamais sur la sortie
  d'erreur : il ne doit ni bloquer ni faire échouer une session.
- Délai maximal d'attente du démon : 500 ms. Démon injoignable, entrée
  illisible, erreur quelconque : aucune sortie.
- Il parle si le niveau courant diffère du dernier niveau dit à cette
  session. Une session jamais vue est réputée avoir entendu `ok`.
- Mémoire : `sessions.json` dans le dossier de données, table
  `session_id → { niveau, vu_a }`, réécrite en entier à chaque changement ;
  les entrées de plus de 7 jours sont omises à la réécriture. Aucun fichier
  n'est supprimé.
- Texte, niveau au moins `attention` :

  ```
  [etiage] Disque en ALERTE : 148 Gio libres sur 1 862, environ 2 h 10 avant saturation.
  Plus gros postes récupérables : clever-ai-code-gen/integration (101 Gio), … 
  Avant toute suppression, interroge l'outil MCP disque_recuperable : il indique
  les obstacles connus (compilation en cours, service, travail non poussé).
  etiage ne supprime rien et ne t'autorise à rien supprimer.
  ```

  Retour à `ok` : `[etiage] Disque revenu à la normale : 412 Gio libres.`

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `une_session_neuve_sur_disque_sain_n_entend_rien` | sortie vide, code 0 |
| `une_session_neuve_en_alerte_est_prevenue` | sortie contient `ALERTE` |
| `le_hook_ne_se_repete_pas` | deux appels, même session, même niveau → second vide |
| `un_changement_de_niveau_est_dit_une_fois` | `alerte` puis `critique` → second appel contient `CRITIQUE` |
| `le_retour_a_la_normale_est_dit` | `alerte` puis `ok` → « revenu à la normale » |
| `deux_sessions_sont_independantes` | session B prévenue même si A l'a déjà été |
| `sans_demon_le_hook_se_tait_et_sort_zero` | port fermé → sortie vide, stderr vide, code 0 |
| `une_entree_illisible_ne_fait_pas_echouer` | stdin `pas du json` → code 0 |

- [ ] **Étapes 2 à 5 :** échec, implémentation, tests verts, commit.

---

### Tâche 14 : installation, garde « aucune suppression », mise en service

**Fichiers :** `crates/cli/src/installer.rs`,
`crates/cli/tests/aucune_suppression.rs`, `README.md`

`etiage installer [--a-blanc]` :

1. copie le binaire courant dans `~/.local/bin/etiage` ;
2. écrit `~/Library/LaunchAgents/org.waxzce.etiage.plist` : `Label`
   `org.waxzce.etiage`, `ProgramArguments` `[~/.local/bin/etiage, daemon]`
   en chemins absolus, `RunAtLoad` et `KeepAlive` à vrai, journaux dans le
   dossier de données ;
3. charge l'agent (`launchctl bootstrap gui/<uid> <plist>`, après un
   `bootout` si l'agent est déjà chargé) ;
4. **affiche**, sans rien modifier d'autre, les deux blocs à ajouter à la
   main : la commande `claude mcp add --transport http etiage
   http://127.0.0.1:47113/mcp`, et le bloc JSON de hook pour
   `~/.claude/settings.json` sur `SessionStart` et `UserPromptSubmit`.

`--a-blanc` affiche ce qui serait fait et ne touche à rien. Le plist ne
pointe jamais vers un répertoire `target/`.

- [ ] **Étape 1 : tests qui échouent**

| Test | Assertion |
|---|---|
| `aucun_appel_de_suppression_hors_de_l_historique` | parcourt `crates/*/src/**/*.rs` ; les motifs `remove_file`, `remove_dir`, `unlink`, `rmdir`, `"rm"` n'apparaissent que dans `crates/sondes/src/historique.rs` |
| `le_plist_pointe_vers_local_bin` | plist généré : premier argument se termine par `/.local/bin/etiage`, ne contient pas `target` |
| `installer_a_blanc_ne_touche_a_rien` | dossier domicile temporaire → aucun fichier créé |
| `installer_n_ecrit_pas_dans_la_configuration_des_harnais` | après installation dans un domicile temporaire : pas de `.claude/` créé |

- [ ] **Étapes 2 à 4 :** échec, implémentation, `scripts/verifier.sh` vert.
- [ ] **Étape 5 :** `README.md` : à quoi sert étiage, installation, les
  cinq commandes, les quatre niveaux et leurs seuils, le fichier
  `config.json`, et la phrase « étiage ne supprime jamais rien ».
- [ ] **Étape 6 : mise en service sur le poste.**
  `cargo build --release -p etiage`, puis
  `./target/release/etiage installer`.
  Vérifier : `launchctl list | grep etiage` montre un PID ;
  `etiage status` répond ; après deux minutes `etiage status` affiche un
  débit ; `etiage inventaire` liste des éléments de `~/work`.
  **Ne pas** ajouter soi-même le serveur MCP ni le hook à la configuration
  de Claude Code : montrer les deux blocs à Quentin, c'est lui qui les pose.
- [ ] **Étape 7 :** commit, `jj bookmark set main -r @-`, `jj git push`,
  vérifier la CI.

---

## Correspondance avec les critères d'acceptation du cahier des charges

| Critère | Tâche et test |
|---|---|
| 1. vague du 12 novembre → `alerte` en 5 min, pas `critique` | 4 |
| 2. disque stable, aucune notification en 24 h | 4 |
| 3. aller-retour autour d'un seuil, une alerte | 3 |
| 4. `disque_etat` sous 50 ms | 10 |
| 5. `reference_par_un_service`, `compilation_en_cours` | 9 |
| 6. aucun appel de suppression | 14 |
| 7. démon arrêté, code 4 | 12 |

## Ce qui reste hors de ce plan

- Toute purge, même confirmée (décision reportée après la version 1).
- Hooks pour Codex et grok : ils interrogent le serveur MCP.
- La pose du serveur MCP et du hook dans la configuration de Claude Code :
  geste de Quentin, à partir des blocs affichés par `etiage installer`.
