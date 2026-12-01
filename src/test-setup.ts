import { beforeAll } from "vitest";
import { configure } from "@testing-library/react";
import { preloadScreens } from "./app/shell";

// Les écrans sont chargés à la demande en production ; les tests les veulent disponibles de façon synchrone.
beforeAll(async () => { await preloadScreens(); });

// Les 55 fichiers de tests tournent en parallèle (un jsdom chacun) : sous charge, un premier rendu dépasse parfois la
// seconde que `findBy*` / `waitFor` accordent par défaut, et le test échoue sans défaut réel. 5 s ne ralentit que
// les tests qui échouent vraiment.
configure({ asyncUtilTimeout: 5000 });
