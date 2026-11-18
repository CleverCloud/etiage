# Règles du dépôt étiage

Reprend la section « Contraintes globales » du plan de construction
(`docs/2026-11-17-plan-de-construction.md`).

- Répertoire du projet : `/Users/waxzce/work/tool/etiage`. Le binaire, la
  commande et le dépôt s'écrivent `etiage`, sans accent.
- **étiage ne supprime jamais rien.** Le seul appel de suppression de fichier
  autorisé dans tout le code est la purge de son propre historique, dans
  `crates/sondes/src/historique.rs`.
- Aucun parcours de disque pendant une vague de compilation, sauf demande
  forcée de l'humain.
- Aucun réseau sortant. Les deux ports écoutent sur `127.0.0.1` seulement.
- `CARGO_INCREMENTAL` désactivé pour ce dépôt (`.cargo/config.toml`).
- Test d'abord. Les noms de tests sont des phrases françaises en snake_case,
  sans accent, qui décrivent le comportement.
- Identifiants, commentaires et messages en français. Les commentaires
  disent le pourquoi, pas le quoi.
- Unités : `GIO = 1 << 30` octets. Les instants sont des secondes depuis
  l'époque Unix (`u64`), les durées des secondes (`u64`).
- Gestion de versions : **jj** colocalisé, pas git (`jj git init
  --colocate`, `jj commit -m`, puis `jj bookmark set main -r @-` avant tout
  `jj git push`).
- Chaque message de commit se termine par une ligne `prompt:` résumant la
  consigne qui a produit le changement.
- Avant chaque commit : `scripts/verifier.sh` doit sortir 0.
- Poste cible : macOS, volume `/System/Volumes/Data`.
