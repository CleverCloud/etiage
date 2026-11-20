# Audit de sécurité d'étiage — 2026-11-20

## Périmètre et méthode

- Revue ligne par ligne des 4 crates (`coeur` pur, `sondes`, `serveur`, `cli`),
  en cherchant : surface réseau, suppressions de fichiers, injection de
  commandes, parcours de disque, blocs `unsafe`, secrets, permissions écrites.
- `cargo audit` sur `Cargo.lock` (195 dépendances).
- Inspection de la config du serveur MCP de `rmcp` 3.11 (vendored dans le
  registre cargo) : validation `Host`/`Origin`, taille max du corps.
- Garde-fou existant rejoué : `crates/cli/tests/aucune_suppression.rs`.

## Constats

| # | Domaine | Constat | Statut |
|---|---|---|---|
| 1 | Suppression de fichiers | Un seul appel de suppression dans tout `crates/*/src/**` : la purge de l'historique propre (30 j) dans `sondes/src/historique.rs`. Vérifié par test automatisé. | OK |
| 2 | Surface réseau | Deux écoutes, toutes deux sur `127.0.0.1` uniquement : port CLI 47114 (TCP) et port MCP 47113 (HTTP). Aucun code réseau sortant (pas de client HTTP en production ; `reqwest` n'entre que via les dev-dependencies de test). | OK |
| 3 | Injection de commandes | Aucun shell (`sh -c`) nulle part. `osascript -e`, `plutil`, `git -C`, `jj -R`, `launchctl` sont appelés en argv. Les chaînes AppleScript échappent `\` et `"` (les noms de postes viennent du disque). Les chemins passés à `git -C`/`jj -R` sont absolus (commencent par `/`), donc jamais pris pour des options. | OK |
| 4 | Parcours de disque | Lecture seule : `symlink_metadata` partout (aucun lien suivi), pas de changement de volume (`st_dev` comparé à la racine), `node_modules`/`.git`/`.jj` ignorés, écriture interdite. | OK |
| 5 | Serveur MCP | rmcp 3.11 valide l'en-tête `Host` contre une allowlist loopback par défaut (anti DNS-rebinding, confirmé en live) et limite le corps des requêtes à 4 Mio. **Corrigé** : `Origin` n'était pas validé par défaut → `.enforce_origin_validation()` ajouté, et `allowed_hosts` épinglés à `127.0.0.1:<port>` / `localhost:<port>`. | CORRIGÉ |
| 6 | Protocole CLI (TCP 47114) | Aucune authentification : tout processus local peut lire l'état et acquitter les alertes (le loopback macOS est partagé entre utilisateurs ; `LOCAL_PEERCRED` n'existe que sur les sockets Unix). Impact limité (lecture de chemins/état, silence d'alertes, déclenchement d'un scan) — aucune suppression possible via le protocole. **Corrité** : plafond d'une ligne de commande à 1 Mio (anti-DoS mémoire). **Recommandé v2** : remplacer le TCP par une socket Unix `0600` dans le dossier de données (le cahier v1 impose le TCP 127.0.0.1:47114, donc pas changé ici). | PARTIEL |
| 7 | Fichiers écrits | Uniquement sous `~/Library/Application Support/etiage/` (historique JSONL, `inventaire.json`, `sessions.json`, `config.json` lu), `~/.local/bin/etiage` (mode 0755) et le plist LaunchAgent (chemin absolu vers `~/.local/bin`, jamais `target/`, testé). L'installeur ne touche à aucune config de harnais. | OK |
| 8 | Secrets | Aucun secret dans le dépôt (grep token/password/secret/api_key), `.gitignore` = `target/`, le token GitLab n'est pas versionné. | OK |
| 9 | `unsafe` | 8 blocs, tous revus et commentés (`statfs`, `proc_listallpids`/`proc_name`/`proc_pidinfo` avec tampons dimensionnés, `getloadavg`, `flock`, `getuid`, `pthread_set_qos_class_self_np`). Aucun pointeur fabriqué à partir de données externes. | OK |
| 10 | Dépendances | `cargo audit` : 0 vulnérabilité. 1 avertissement « chrono 0.4.45 non maintenu » (RUSTSEC-2026-0543, transitif de `rmcp`, aucun correctif disponible) — informatif. | OK |
| 11 | Disponibilité | Les `.lock().unwrap()` paniqueraient si un mutex était empoisonné ; le démon mourrait et launchd le relancerait (KeepAlive). Pas d'impact confidentialité/intégrité. | NOTÉ |
| 12 | Hook | Lecture stdin bornée en pratique (JSON du harnais), délai 500 ms, jamais d'échec (exit 0, stderr vide) : un harnais compromis ne peut pas faire échouer une session via étiage. | OK |

## Corrections appliquées dans ce commit

1. `crates/serveur/src/mcp.rs` : `enforce_origin_validation()` +
   `allowed_hosts` épinglés (`127.0.0.1:<port>`, `localhost:<port>`) — toute
   requête portant un `Origin` navigateur est refusée (403), le `Host` doit
   être exactement le loopback attendu.
2. `crates/serveur/src/protocole.rs` : `TAILLE_MAX_LIGNE = 1 Mio` —
   `lire_ligne` tronque, une ligne trop longue ferme la connexion sans
   réponse. Tests : ligne normale lue, ligne de 2 Mio rejetée, commandes
   inconnues/illisibles → `{"error": ...}`.

## Recommandations (non appliquées, hors v1)

- Socket Unix `0600` pour le protocole CLI à la place du TCP loopback.
- Purge « confirmée » (v2) : prévoir un canal de confirmation explicite
  (humain uniquement) avant toute suppression — hors périmètre v1 par
  décision du cahier des charges.
