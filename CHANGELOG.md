# Journal

## 0.1.1 — 2026-12-09

- Le code, les commentaires, les messages et les tests sont en anglais.
  Les clés déjà écrites (config, inventaire, historique, réponses MCP)
  restent les noms français.
- `etiage installer` déclare le serveur MCP `http://127.0.0.1:47113/mcp`
  auprès des harnais dont la CLI est présente, via mcp-install 0.5.0
  (portée utilisateur). Il n'écrit pas leurs fichiers. Le hook Claude
  Code reste à coller à la main. Un harnais absent, ou Amazon Q qui ne
  prend pas HTTP, laisse quand même le binaire et le LaunchAgent en place.

## 0.1.0 — 2026-12-07

Première version livrable du cahier des charges v1.

- Un `rustc` déjà au-dessus du seuil ne déclenche plus de parcours complet,
  y compris au démarrage du démon. Si une vague commence pendant un
  parcours complet, celui-ci s'arrête. Un rafraîchissement continue.
- Une mesure coupée par la charge ou par cette annulation garde l'index
  et les tailles déjà connues. Une racine absente ou illisible ne fait
  plus disparaître les répertoires qu'on y avait trouvés.
- Un client MCP qui se désabonne, dont le transport se ferme, ou qui
  annule `subscriptions/listen` (protocole 2026-07-28) ne reçoit plus
  `resources/updated`.
- Un dépôt jj sans `.git` à la racine, poussé et propre, n'est plus
  classé « non poussé » à cause du commit de copie de travail vide.
- Le LaunchAgent s'appelle `com.clever-cloud.etiage`. Un agent déjà chargé
  sous l'ancien nom n'est pas arrêté par le nouvel installateur.
- L'installation passe par `brew install CleverCloud/misc/etiage`,
  puis `etiage installer`. Le binaire publié vise Apple Silicon. La formule
  vit dans `CleverCloud/homebrew-misc` et suit les releases GitHub.
