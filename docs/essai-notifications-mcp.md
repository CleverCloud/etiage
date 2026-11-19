# Essai — les notifications MCP sont-elles remontées au modèle ?

Essai de la tâche 11, étape 5, mené le 2026-11-19 sur ce poste.

## Ce qui a été fait

- Démon réel lancé avec un `config.json` de test (ports 47213/47214, dossier de
  données temporaire, seuils abaissés à 158 Gio puis 150 Gio ; disque réel à
  ~156-162 Gio, en baisse).
- Un client MCP réel (SDK `rmcp` 3.11, transport streamable HTTP, protocole
  2025-06-18) s'est connecté, a appelé `disque_etat`, puis s'est abonné à
  `etiage://etat` et a attendu les notifications spontanées.
- Une montée de niveau a été provoquée en écrivant un fichier de 4 Gio sur le
  volume surveillé (supprimé ensuite) : `ok` → `attention` en quelques tours
  de 5 s. Le démon a aussi basculé `attention` → `alerte` naturellement via le
  critère « temps restant » (débit ~16,7 Mo/s, ~2 h 29 restantes).
- Le serveur a été déclaré dans un projet Claude Code jetable
  (`claude mcp add --transport http etiage http://127.0.0.1:47213/mcp`, scope
  local, retiré après l'essai).

## Ce qui a été observé

- `disque_etat` répond correctement au client MCP (niveau, libres, débits,
  temps restant, plus gros postes).
- Après la montée provoquée, le client abonné a reçu la notification
  `notifications/resources/updated` pour `etiage://etat` : **le push serveur
  atteint bien un client MCP connecté** (observé côté client via
  `on_resource_updated`).
- `resources/subscribe` (legacy) renvoie `-32601` avec un client qui négocie
  la version 2026-07-28 (SEP-2567 a remplacé subscribe par
  `subscriptions/listen`) ; le handler legacy `subscribe` du serveur accepte
  l'abonnement en 2025-06-18.
- Le passage par le CLI `claude` n'a pas pu être mené à bout ici : la session
  OAuth de ce poste est expirée (« OAuth session expired »), aucun appel au
  modèle n'a pu être fait. Aucun jugement possible sur la remontée au modèle.

## Conclusion

Le mécanisme de push MCP fonctionne au niveau protocole : un démon peut émettre
`resources/updated` vers les clients abonnés. **Qu'un harnais comme Claude
Code remonte cette notification au modèle sans que celui-ci interroge quoi que
ce soit reste non démontré** (essai interrompu faute d'authentification). Cela
ne change pas le plan : l'alerte réelle vers l'agent passe par le hook
(`etiage hook claude-code`, tâche 13), et le MCP sert à répondre quand on
interroge (`disque_etat`, `disque_recuperable`, `disque_historique`).
