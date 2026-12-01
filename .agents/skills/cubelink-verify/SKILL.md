---
name: cubelink-verify
description: "Avant de déclarer une tâche Cubelink terminée, de committer ou d'ouvrir une PR : lance scripts/verify.sh et rapporte la sortie réelle."
---

# cubelink-verify

Avant d'écrire « terminé », de committer ou d'ouvrir une PR. Le contenu des modes est dans `AGENTS.md`, section « Vérification ».

1. Pendant le travail : `bash scripts/verify.sh --quick`. Avant la PR : `bash scripts/verify.sh --pr`.
2. « déjà vert pour cet arbre » : le tampon `.git/cubelink-verify.stamp` correspond à l'arbre actuel ; citer cette ligne, ne pas relancer.
3. Jamais ici les scénarios `host/tests/` ni `E2E_REAL*` : ils ouvrent des fenêtres ou le jeu.
4. Un échec se rapporte tel quel (commande, cause) ; ne jamais contourner, désactiver ni reformater un test étranger au chantier pour passer.
5. Les fichiers non suivis ne sont couverts par la signature que par leur nom : le signaler si le script en liste.

## Rapport final (obligatoire)
- Commandes lancées et leur code de sortie.
- Fichiers modifiés (`git diff --stat`).
- Tests ignorés et pourquoi ; risques restants.
- Ce qui n'a pas été vérifié, tests réels compris : sans test réel, « non vérifiée en réel ».

Interdit : « devrait fonctionner », « sans doute corrigé », toute affirmation « terminé » sans sortie de commande, diff ou tampon à l'appui.
