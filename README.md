# étiage

Disk-space watchdog for a macOS workstation. It measures, warns, and never deletes.

étiage surveille l'espace libre d'un Mac où des compilations Rust remplissent
le disque sans prévenir. Toutes les 30 secondes il mesure l'espace libre,
estime le temps avant saturation, et en tire un niveau : `ok`, `attention`,
`alerte` ou `critique`. Il prévient l'humain par une notification macOS, et
les agents par un serveur MCP et un hook. Il inventorie ce qui est
récupérable, et signale ce qu'il vaut mieux ne pas toucher (compilation en
cours, service, travail non poussé).

**Il ne supprime jamais rien.** La suppression reste une décision humaine.

Le même mode d'emploi, en anglais, s'affiche avec `etiage tutorial`.

Spec : [`docs/2026-11-17-cahier-des-charges.md`](docs/2026-11-17-cahier-des-charges.md).

## Installer

Un Mac Apple Silicon. Le volume mesuré par défaut est `/System/Volumes/Data`.

```sh
brew install CleverCloud/misc/etiage
etiage installer
```

Homebrew pose le binaire. `etiage installer` le recopie dans
`~/.local/bin/etiage`, écrit le LaunchAgent `com.clever-cloud.etiage`
(qui lance `etiage daemon` à l'ouverture de session et le relance s'il
s'arrête), et déclare le serveur MCP auprès des harnais dont la CLI est
présente. Il affiche ensuite le hook Claude Code, à coller à la main :
aucune CLI de harnais ne sait poser ce hook.

Il n'écrit pas les fichiers de configuration des harnais. Il appelle
leurs commandes, par la crate
[mcp-install](https://github.com/CleverCloud/mcp-install) 0.5.0.
La portée est celle de l'utilisateur. Un harnais absent est signalé, et
l'installation continue. Amazon Q ne prend qu'un serveur stdio : il est
signalé aussi. `etiage installer --dry-run` affiche les commandes sans
les lancer et sans rien écrire.

Sans Homebrew, avec Rust 1.100 :

```sh
cargo build --release -p etiage
./target/release/etiage installer
```

Les données (configuration, historique, index) vont dans
`~/Library/Application Support/etiage/`.

### Brancher un agent

Le serveur MCP écoute sur `http://127.0.0.1:47113/mcp`, sans
authentification, et ne répond qu'en local. `etiage installer` le déclare
sous le nom `etiage` pour Claude Code, Codex, pi, Grok, OpenCode, Vibe,
Gemini, Cline et Amp. Relancer la commande reprend un harnais installé
entre-temps.

Le hook Claude Code se colle dans `~/.claude/settings.json`, sur
`SessionStart` et `UserPromptSubmit` :

```json
{
  "hooks": {
    "SessionStart": [
      { "matcher": "", "hooks": [{ "type": "command", "command": "etiage hook claude-code" }] }
    ],
    "UserPromptSubmit": [
      { "matcher": "", "hooks": [{ "type": "command", "command": "etiage hook claude-code" }] }
    ]
  }
}
```

Le hook ne bloque jamais une session : s'il ne joint pas le démon, il se
tait et sort 0. Il parle au début d'une session, puis seulement quand le
niveau change.

## S'en servir

| Moment | Commande |
|---|---|
| Le disque va-t-il bien ? | `etiage status` |
| Qu'est-ce qui prend la place ? | `etiage inventory` |
| Depuis quand ça descend ? | `etiage history --since 24h` |
| J'ai vu, cesse de rappeler | `etiage acknowledge --for 4h` |
| Le mode d'emploi, en anglais | `etiage tutorial` |

`etiage status` sort 0 pour `ok`, 1 pour `attention`, 2 pour `alerte`,
3 pour `critique`, 4 si le démon ne répond pas. `--json` donne l'état brut,
pour `status`, `inventory` et `history`.

`etiage inventory` est en lecture seule. Il décrit chaque poste récupérable
et les obstacles connus. `--force` relance une mesure même pendant une vague
de compilation ; sans ce drapeau, étiage ne parcourt pas le disque tant que
`rustc` est chargé.

`etiage acknowledge --for 4h` fait taire les rappels du niveau courant. Une
montée de niveau parle quand même.

## Ce que voit un agent

Le serveur MCP écoute sur `http://127.0.0.1:47113/mcp`. Rien ne sort de la
machine. Il n'a pas d'authentification : un processus local peut lire l'état.

| Outil ou ressource | Rend |
|---|---|
| `disk_state` | niveau, espace libre, débits, temps restant, plus gros postes |
| `disk_recoverable` | l'inventaire ; `refresh: true` le remesure, au plus une fois par 15 min |
| `disk_history` | échantillons agrégés, 24 h par défaut |
| `etiage://state` | comme `disk_state`, avec une notification à chaque changement |

Devant une alerte : `disk_state` pour le temps restant, `disk_recoverable`
pour les candidats, et laisser ce qui a un obstacle. étiage indique. Il
n'autorise aucune suppression.

## Niveaux

Le niveau est le pire des deux : espace libre, ou temps restant. Le temps
restant sort de la pente la plus pessimiste entre une fenêtre de 5 minutes
et une fenêtre de 60 minutes.

| Niveau | Espace libre | ou temps restant |
|---|---|---|
| `ok` | plus de 300 Gio | plus de 12 h |
| `attention` | moins de 300 Gio | moins de 12 h |
| `alerte` | moins de 150 Gio | moins de 3 h |
| `critique` | moins de 50 Gio | moins de 45 min |

On monte de niveau tout de suite. On ne redescend qu'après 10 minutes sous
le seuil. Une alerte à chaque montée, puis un rappel seulement si la
situation empire : 20 Gio de moins en `alerte`, 5 Gio en `critique`. Un
niveau stable ne rappelle rien.

## Configuration

`~/Library/Application Support/etiage/config.json`. Absent, ce sont les
défauts. Un fichier partiel est valide : les champs manquants restent aux
défauts.

```json
{
  "volume": "/System/Volumes/Data",
  "racines": ["/Users/exemple/work"],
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

`racines` sont les répertoires que l'inventaire parcourt. Les seuils sont
en octets (`1 Gio = 1 << 30`) et en secondes. `seuil_vague` est le nombre
de processus `rustc` à partir duquel étiage considère qu'une compilation est
en cours et s'abstient de parcourir le disque.

## Développement

```sh
./scripts/verifier.sh   # fmt, clippy -D warnings, tests de tout l'espace de travail
```

La CI GitHub, comme la CI GitLab du fichier `.gitlab-ci.yml`, tourne sous
Linux et ne construit que `etiage-coeur` : les sondes, le démon et
l'installateur appellent des API macOS. `scripts/verifier.sh` est la
vérification complète, sur un Mac.

Une étiquette `v*` publie le binaire Apple Silicon sur la release GitHub.
Le tap `CleverCloud/homebrew-misc` (celui de `mdr`) aligne ensuite
`Formula/etiage.rb` sur cette archive.

Licence [Apache-2.0](LICENSE).
