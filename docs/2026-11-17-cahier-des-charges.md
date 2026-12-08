# étiage — cahier des charges

Surveillance de l'espace disque d'un poste macOS où une flotte d'agents LLM
compile du Rust en continu, avec alerte des humains et des agents via MCP.

Statut : validé par Quentin le 2026-11-17. Rien n'est construit.
Les points marqués **[choix de Claude]** n'ont pas été décidés par Quentin.

## 1. Pourquoi

Faits mesurés sur ce poste entre le 9 et le 17 novembre 2026 (disque de
1,8 Tio, volume `/System/Volumes/Data`) :

- L'espace libre est passé de 443 Gio à 177 Gio en quatre jours, et une fois
  de 221 à 171 Gio pendant un seul run de mise à jour.
- Pic mesuré : 48 Gio écrits en 16 minutes (soit 180 Gio/h en moyenne sur
  la vague), puis 63 Gio/h mesurés sur 90 secondes en fin de vague. À
  170 Gio libres, cela laisse entre une et trois heures.
- La cause dominante est toujours la même : les répertoires
  `target/**/incremental/` de Rust. 235 Go dans `~/work/cc` le 9 novembre,
  430 Go sous `~/work` le 17, dont 101 Go pour un seul projet.
- `cargo-sweep` ne les voit pas (il ne traite que les artefacts à empreinte,
  et rien de moins de 7 jours). Le nettoyage déjà en place a rendu 182 Mio
  un jour où 45 Go de caches s'étaient accumulés.
- Personne n'a été prévenu. Chaque épisode a été découvert parce que Quentin
  a demandé « on est full disk ? ».

Le besoin n'est donc pas de nettoyer : c'est de **savoir à temps**, et de
savoir **quoi** grossit, pour qu'un humain ou un agent décide.

## 2. Ce que fait étiage

1. Mesure l'espace libre à intervalle fixe et en garde l'historique.
2. Calcule la vitesse de remplissage et le temps restant avant saturation.
3. En déduit un niveau : `ok`, `attention`, `alerte`, `critique`.
4. Inventorie ce qui est récupérable, en lecture seule, avec pour chaque
   élément ce qu'il faut savoir avant d'y toucher.
5. Prévient : l'humain par notification macOS, les agents par MCP et par
   un hook.

## 3. Buts, non-buts, anti-buts

**Buts**

- Un changement de niveau est signalé en moins de 60 secondes.
- Un agent qui interroge étiage sait en un appel : le niveau, le temps
  restant, et les trois plus gros postes récupérables.
- Le coût d'étiage est négligeable sur une machine déjà à charge 90 :
  la mesure de base est un appel `statfs`, pas un parcours de disque.

**Non-buts (version 1)**

- Supprimer quoi que ce soit. étiage ne possède aucun code de suppression.
- Surveiller plusieurs machines, ou autre chose que le disque.
- Remplacer le nettoyage déjà en place sur le poste.

**Anti-buts** — ce qui ferait d'étiage un échec même s'il fonctionne

- Une suppression automatique. Trois incidents du 9 au 17 novembre montrent
  qu'un cache « évidemment jetable » ne l'est pas toujours : un LaunchAgent
  lançait son binaire depuis un `target/` purgé ; un répertoire purgé était
  revendiqué par une autre session ; un projet compilait deux minutes avant
  la suppression de son cache.
- Un parcours de disque lancé pendant une vague de compilation, qui
  aggraverait la charge qu'il mesure.
- Des alertes répétées au point d'être ignorées.
- Un chiffre « récupérable » faux. Sur APFS, la somme des tailles de
  fichiers surestime : 285 Gio annoncés pour 95 Gio réellement rendus le
  29 octobre.

## 4. Architecture

Un seul démon par poste, lancé par launchd, qui sert tout le monde.
**[choix de Claude]**

```
            launchd (LaunchAgent, KeepAlive)
                     |
                 etiage daemon
        +------------+-------------+
        |            |             |
   échantillonneur  inventaire   serveur MCP (HTTP, 127.0.0.1)
   statfs / 30 s    à la demande       |
        |            |          sessions Claude Code, Codex, grok…
     historique   cache du
     (fichier)    dernier inventaire
        |
   moteur de niveaux ──> notification macOS
```

Plus une commande `etiage` qui interroge le démon : `etiage status`,
`etiage inventaire`, `etiage historique`.

Pourquoi un démon unique en HTTP plutôt qu'un serveur MCP stdio par
session : sur ce poste, sept exemplaires d'un même serveur MCP stdio
tournaient en parallèle, dont un vieux de 14 jours. Un démon unique a un
seul historique, un seul inventaire, et ne se multiplie pas avec les
sessions.

**Installation.** Le binaire est copié dans `~/.local/bin/etiage` ; le
LaunchAgent pointe là, jamais dans un `target/`.

## 5. Mesure et niveaux

**Échantillon.** Toutes les 30 secondes : octets libres et totaux du volume
(appel `statfs`), horodatage, nombre de processus `rustc`. Rien d'autre.

**Vitesse.** Pente de l'espace libre sur deux fenêtres glissantes : 5 minutes
(détecte une vague) et 60 minutes (tendance). Le temps restant est calculé
sur la plus pessimiste des deux, et vaut « indéterminé » si l'espace libre
ne baisse pas.

**Vague.** Le nombre de `rustc` relevé à chaque échantillon sert de signal :
il y a « vague » quand il dépasse un seuil configurable (défaut : 4) sur
deux échantillons consécutifs. Ce signal ne change pas le niveau ; il
interdit les parcours de disque (§6). **[choix de Claude]**

**Niveaux.** Le niveau est le pire des deux critères. Seuils par défaut,
tous configurables, validés par Quentin :

| Niveau | Espace libre | ou temps restant |
|---|---|---|
| `ok` | plus de 300 Gio | plus de 12 h |
| `attention` | moins de 300 Gio | moins de 12 h |
| `alerte` | moins de 150 Gio | moins de 3 h |
| `critique` | moins de 50 Gio | moins de 45 min |

**Anti-rebond.** On monte de niveau tout de suite ; on ne redescend qu'après
10 minutes consécutives sous le seuil. Une alerte par montée de niveau, puis
un rappel seulement si la situation a empiré depuis la dernière alerte :
20 Gio de moins en `alerte`, 5 Gio de moins en `critique`. Un niveau qui
dure des jours sans bouger ne rappelle donc rien. `etiage acquitter
--pendant 4h` fait taire les rappels du niveau courant ; une montée de
niveau passe toujours. **[choix de Claude]**

**Historique.** Un fichier d'échantillons en ajout seul sous
`~/Library/Application Support/etiage/`, purgé au-delà de 30 jours.
Pas de base de données. **[choix de Claude]**

## 6. Inventaire du récupérable

Lecture seule et annulable. Deux mécanismes, pour ne jamais parcourir le
disque pendant une vague **[choix de Claude]** :

- **Parcours complet** des racines : il découvre les répertoires de build
  et les mémorise dans un index. Il ne tourne que hors vague, au plus une
  fois par heure, ou sur demande de l'humain (`etiage inventaire --forcer`).
- **Rafraîchissement** : remesure uniquement les répertoires déjà dans
  l'index. C'est lui qui tourne à l'entrée en `attention`, même en vague.

Une réponse contient toujours le dernier état connu, avec son âge et la
mention « partiel » si le parcours complet n'a pas pu aboutir. Une demande
de relance venue d'un agent (outil MCP) déclenche au plus un
rafraîchissement, et seulement si le précédent a plus de 15 minutes :
vingt agents alertés en même temps ne lancent pas vingt mesures.

**Racines parcourues** : liste configurable, par défaut `~/work`.

**Ce qui est cherché**, par ordre de rendement constaté :

1. `target/**/incremental/` — jetable, se reconstruit seul.
2. `target/` entiers de worktrees.
3. Caches d'outils : `~/.cache/uv`, `~/.cargo/registry`, Homebrew, npm, bun,
   `DerivedData`.

**Pour chaque élément, étiage rapporte** :

- le chemin, la taille, l'ancienneté de la dernière écriture ;
- `compilation_en_cours` : un `cargo` ou `rustc` a son répertoire de travail
  dans le projet ;
- `reference_par_un_service` : un LaunchAgent ou LaunchDaemon désigne un
  fichier sous ce répertoire ;
- pour un répertoire de travail versionné — worktree git (y compris ceux
  créés par les harnais d'agents) ou workspace jj : fichiers non commités,
  et commits qu'aucune référence distante ne contient. C'est ce dernier
  critère qui compte, pas le nom de branche : les bookmarks jj ne suivent
  pas le travail. Si l'état ne peut pas être établi, la famille est
  `inconnu`, jamais `sans_obstacle_connu` ; **[choix de Claude]**
- `verrou` : un fichier de verrou d'outil est tenu (cas du cache `uv`).

étiage ne conclut pas « purgeable ». Il classe en trois familles :
`sans_obstacle_connu`, `obstacle` (avec la raison), `inconnu`.

**Tailles.** Mesurées en blocs alloués, pas en taille de fichier, et
présentées comme une borne haute. La réponse rappelle que seul l'écart
d'espace libre après coup fait foi.

**Charge.** L'inventaire tourne en priorité basse et se suspend si la charge
système dépasse un seuil configurable.

## 7. Alerte

**Humain.** Notification macOS à chaque montée de niveau et à chaque rappel :
niveau, espace libre, temps restant, plus gros poste.

**Agents, par MCP.** Outils exposés :

| Outil | Rend |
|---|---|
| `disque_etat` | niveau, libre, total, vitesses, temps restant, depuis quand |
| `disque_recuperable` | dernier inventaire, avec son âge ; option pour en relancer un |
| `disque_historique` | échantillons agrégés sur une période |

Une ressource `etiage://etat` est aussi publiée, avec notification de
changement pour les clients qui s'y abonnent.

**Scripts.** `etiage status` sort avec un code par niveau (0 `ok`,
1 `attention`, 2 `alerte`, 3 `critique`) et une ligne de texte. Ces codes
sont faits pour des scripts, pas pour être branchés tels quels dans un
hook : dans Claude Code, le code 2 d'un hook d'avant-outil bloque l'appel.

**Agents, par hook.** Une sous-commande dédiée, `etiage hook claude-code`,
produit la sortie que le harnais attend pour glisser l'état du disque dans
le contexte de l'agent. Elle ne parle qu'au début de session et à chaque
changement de niveau, pas à chaque appel d'outil, et ne bloque rien en
version 1 ni après (décision 3 du §11). Seul Claude Code est couvert en
version 1 ; Codex et grok interrogent le serveur MCP. Le format exact de
sortie du hook est à vérifier sur la documentation de Claude Code au moment
de construire. **[choix de Claude]**

**Installation des clients.** `etiage installer` pose le binaire et le
LaunchAgent, puis affiche les blocs de configuration à ajouter (serveur MCP,
hook). Il ne modifie pas lui-même les fichiers de configuration des
harnais, que d'autres sessions partagent. **[choix de Claude]**

> **Incertitude à lever par un essai avant de planifier.** MCP est un
> protocole où le client interroge. Je ne sais pas si Claude Code remonte au
> modèle une notification émise par un serveur MCP. Si ce n'est pas le cas,
> « alerter via MCP » se réduit à « répondre quand on demande », et c'est le
> hook qui porte l'alerte réelle. L'essai tient en une heure.

## 8. Écrit pour être codé par des agents

Contraintes de forme, reprises de ce qui a déjà marché :

- **Cœur pur.** Le calcul des vitesses, des niveaux et de l'anti-rebond ne
  touche ni l'horloge ni le disque : il reçoit des échantillons et rend des
  décisions. Horloge, `statfs`, liste de processus et système de fichiers
  passent par des traits, avec des doubles de test.
- **Test d'abord**, noms de tests en français décrivant le comportement
  (`un_niveau_ne_redescend_pas_avant_dix_minutes`).
- **Un espace de travail, quatre crates** : `coeur` (pur), `sondes` (accès
  système), `serveur` (MCP et démon), `cli`. Aucune ne dépasse ce qu'un agent
  relit en une passe.
- **Peu de dépendances** : `tokio`, `serde`, `clap`, `tracing`, `libc`,
  et le SDK MCP officiel `rmcp`. Pas de base de données, pas de réseau
  sortant.
- **Toolchain épinglée** par `rust-toolchain.toml`, édition 2024.
- **`CARGO_INCREMENTAL=0`** dans `.cargo/config.toml` du dépôt : étiage ne
  doit pas nourrir le problème qu'il surveille.
- **Dépôt** public `https://github.com/CleverCloud/etiage`, sous jj
  colocalisé, CI à trois jobs (format, clippy, tests). Sous Linux elle ne
  couvre que le cœur ; le reste est macOS.
- **Critères d'acceptation = scénarios rejoués.** Chaque épisode du §1
  devient une suite d'échantillons et un test. Il n'existe pas de relevés
  bruts : seulement quelques points mesurés à la main (annexe). Les suites
  sont donc reconstruites par interpolation entre ces points, et rangées
  dans le dépôt comme fichiers de données.

## 9. Critères d'acceptation

1. Rejoué sur la vague du 12 novembre (221 → 173 Gio en 16 min), étiage
   passe en `alerte` dans les cinq premières minutes. Le niveau `critique`
   n'est pas attendu sur ce scénario.
2. Sur un disque stable à 400 Gio, aucune notification en 24 heures.
3. Un aller-retour autour d'un seuil ne produit qu'une alerte.
4. `disque_etat` répond en moins de 50 ms, démon chargé ou non.
5. L'inventaire signale `reference_par_un_service` pour un `target/` dont un
   LaunchAgent lance un binaire, et `compilation_en_cours` pour un projet
   où `cargo` tourne.
6. Aucun appel de suppression de fichier n'existe hors de la purge de
   l'historique propre à étiage (vérifié par un test sur le code source).
7. Démon arrêté, `etiage status` le dit et sort avec un code distinct (4).

## 10. Laissé au constructeur

Format exact du fichier d'historique, structure interne des crates,
bibliothèque de notification macOS, forme des messages d'erreur, détail du
transport HTTP du serveur MCP et choix du port.

## 11. Décisions de Quentin (2026-11-17)

1. **Seuils et modèle de la vague** du §5 : validés tels quels.
2. **Canal humain** : la notification macOS seule. Pas de Slack ni de
   Telegram.
3. **Agents** : informés, jamais bloqués. Aucun hook ne refuse une
   compilation.

4. **Nom** : étiage. La commande, le binaire et le dépôt s'écrivent sans
   accent : `etiage`.
5. **Dépôt public** : `https://github.com/CleverCloud/etiage`.
6. **Version 2 (purge à confirmer)** : pas de décision avant la fin de la
   version 1. La version 1 n'en tient pas compte.
7. **Construction** : le plan sert de prompt à une session de construction
   distincte ; il doit donc se suffire à lui-même.

## Annexe — points mesurés

Volume `/System/Volumes/Data`, 1,8 Tio. Espace libre relevé à la main.

| Date | Libre | Contexte |
|---|---|---|
| 29 oct. | 813 Gio | après nettoyage |
| 9 nov. | 167 Gio | 235 Go de caches incrémentaux dans `~/work/cc` |
| 9 nov. | 374 Gio | après purge de ces caches |
| 11 nov. | 355 Gio | fin de run |
| 12 nov. 00:51 | 221 Gio | 30 `rustc`, charge 38 |
| 12 nov. 01:15 | 173 Gio | charge 92 ; 16 minutes de run entre les deux |
| 12 nov. 01:17 | 171 Gio | 1 635 Mio perdus en 90 s, 8 `rustc` |
| 13 nov. | 443 Gio | 331 Go de caches incrémentaux sous `~/work` |
| 17 nov. 03:09 | 190 Gio | 430 Go de caches incrémentaux |
| 17 nov. | 177 Gio | 36 `rustc` |
| 17 nov. | 417 Gio | après purge de 21 caches |
