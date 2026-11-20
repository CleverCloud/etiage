# étiage

Surveillance de l'espace disque d'un poste macOS. Un démon mesure l'espace
libre toutes les 30 secondes, calcule un niveau (`ok`, `attention`, `alerte`,
`critique`), alerte l'humain par notification macOS et les agents par MCP et
par hook — et **ne supprime jamais rien** : il inventorie ce qui est
récupérable, c'est l'humain qui décide.

Spec : `docs/2026-11-17-cahier-des-charges.md`. Plan de construction :
`docs/2026-11-17-plan-de-construction.md`.

## Installation

```sh
cargo build --release -p etiage
./target/release/etiage installer          # pose ~/.local/bin/etiage + le LaunchAgent
./target/release/etiage installer --dry-run # print without touching anything
```

Le binaire est copié dans `~/.local/bin/etiage` ; le LaunchAgent
(`org.waxzce.etiage`) pointe dessus, jamais dans un `target/`. `launchctl`
le garde en vie. Données (historique, config) dans
`~/Library/Application Support/etiage/`.

## Commandes

| Commande | Effet |
|---|---|
| `etiage daemon` | lance le démon (launchd le relance) |
| `etiage status [--json]` | état courant ; codes de sortie 0 `ok`, 1 `attention`, 2 `alerte`, 3 `critique`, 4 démon injoignable |
| `etiage inventory [--force] [--json]` | ce qui est récupérable, en lecture seule |
| `etiage history [--since 7d] [--json]` | échantillons agrégés |
| `etiage acknowledge --for 4h` | fait taire les rappels du niveau courant |
| `etiage hook claude-code` | sortie pour un hook de harnais (ne bloque jamais, sort 0) |
| `etiage installer [--dry-run]` | pose le binaire et le LaunchAgent, affiche les blocs de config |
| `etiage tutorial` | affiche un tutoriel : pourquoi étiage existe et comment l'utiliser |

## Niveaux

Le niveau est le pire de deux critères, espace libre et temps restant
(calculé sur la pente la plus pessimiste de deux fenêtres glissantes,
5 min et 60 min) :

| Niveau | Espace libre | ou temps restant |
|---|---|---|
| `ok` | plus de 300 Gio | plus de 12 h |
| `attention` | moins de 300 Gio | moins de 12 h |
| `alerte` | moins de 150 Gio | moins de 3 h |
| `critique` | moins de 50 Gio | moins de 45 min |

Anti-rebond : on monte de niveau immédiatement, on ne redescend qu'après
10 minutes sous le seuil. Une alerte par montée de niveau, puis un rappel
seulement si la situation a empiré (20 Gio de moins en `alerte`, 5 Gio en
`critique`). Un niveau stable des jours ne rappelle rien.

## Configuration

`~/Library/Application Support/etiage/config.json`, absent = défauts,
fichier partiel valide :

```json
{
  "volume": "/System/Volumes/Data",
  "racines": ["/Users/quentin/work"],
  "periode_s": 30,
  "port_mcp": 47113,
  "port_cli": 47114,
  "charge_max": 60.0,
  "seuils": {
    "attention": { "libres": 322122547200, "restant_s": 43200 },
    "alerte":    { "libres": 161061273600, "restant_s": 10800 },
    "critique":  { "libres": 53687091200,  "restant_s": 2700 },
    "fenetre_courte_s": 300,
    "fenetre_longue_s": 3600,
    "descente_s": 600,
    "rappel_alerte": 21474836480,
    "rappel_critique": 5368709120,
    "seuil_vague": 4
  }
}
```

## Canaux d'alerte

- **Humain** : notification macOS à chaque montée de niveau et à chaque
  rappel (niveau, espace libre, temps restant, plus gros poste).
- **Agents, par MCP** : serveur streamable HTTP sur `http://127.0.0.1:47113/mcp`
  avec les outils `disk_state`, `disk_recoverable`, `disk_history`
  et la ressource `etiage://state` (avec notification de changement).
- **Agents, par hook** : `etiage hook claude-code` ne parle qu'au début de
  session et à chaque changement de niveau ; il ne bloque jamais rien.

`etiage installer` affiche les deux blocs à ajouter à la main (le serveur
MCP et le hook dans `~/.claude/settings.json`) : il ne touche pas lui-même
aux fichiers de configuration des harnais, que d'autres sessions partagent.

## Architecture

Quatre crates, un cœur pur testé sans horloge ni disque :

```
crates/coeur    calculs purs (échantillons → décisions) : seuils, vitesses,
                niveaux, anti-rebond, moteur d'alerte, inventaire, texte
crates/sondes   accès système macOS : statfs, processus, notifications,
                historique JSONL, parcours de disque en lecture seule
crates/serveur  le démon : boucle de mesure, protocole CLI sur
                127.0.0.1:47114, serveur MCP rmcp sur 47113
crates/cli      le binaire `etiage` : daemon, status, inventory,
                history, acknowledge, hook, installer
```

## Développement

```sh
./scripts/verifier.sh   # cargo fmt --check + clippy -D warnings + test --workspace
```

Tests écrits d'abord, noms en français. jj colocalisé, toolchain épinglée
(`rust-toolchain.toml`), `CARGO_INCREMENTAL=0` dans `.cargo/config.toml` :
étiage ne doit pas nourrir le problème qu'il surveille.

Le test `crates/cli/tests/aucune_suppression.rs` garantit qu'aucun appel de
suppression de fichier n'existe hors de la purge de l'historique propre à
étiage (30 jours).
