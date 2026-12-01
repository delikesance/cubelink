// Faux Modrinth de test : jars factices, catalogue déterministe, mod maison et modpack .mrpack.
import { buildZip, sha1, sha256, sha512 } from './zip.mjs';

function fabricJar({ id, name, version, description }) {
  return buildZip([
    { name: 'META-INF/MANIFEST.MF', data: 'Manifest-Version: 1.0\r\n\r\n' },
    {
      name: 'fabric.mod.json',
      data: JSON.stringify({ schemaVersion: 1, id, version, name, description, environment: '*', depends: { fabricloader: '*', minecraft: '1.21.1' } }, null, 2),
    },
    { name: `${id}/Fake.class`, data: Buffer.from(`FAKE-CLASS:${id}:${version}`) },
  ]);
}
function forgeJar({ id, name, version, description }) {
  const toml = [
    'modLoader="javafml"',
    'loaderVersion="[1,)"',
    'license="MIT"',
    '',
    '[[mods]]',
    `modId="${id}"`,
    `version="${version}"`,
    `displayName="${name}"`,
    `description='''${description}'''`,
    '',
  ].join('\n');
  return buildZip([
    { name: 'META-INF/MANIFEST.MF', data: 'Manifest-Version: 1.0\r\n\r\n' },
    { name: 'META-INF/neoforge.mods.toml', data: toml },
    { name: `${id}/Fake.class`, data: Buffer.from(`FAKE-CLASS:${id}:${version}`) },
  ]);
}

const MC = '1.21.1';
const DEFS = [
  { n: 1, slug: 'cubelink-alpha', title: 'Alpha Lib', loader: 'fabric', desc: 'Bibliothèque factice alpha.' },
  { n: 2, slug: 'cubelink-beta', title: 'Beta Tweaks', loader: 'fabric', desc: 'Ajustements factices beta.' },
  { n: 3, slug: 'cubelink-gamma', title: 'Gamma Render', loader: 'fabric', desc: 'Rendu factice gamma.' },
  { n: 4, slug: 'cubelink-delta', title: 'Delta Storage', loader: 'neoforge', desc: 'Stockage factice delta.' },
  { n: 5, slug: 'cubelink-epsilon', title: 'Epsilon Extras', loader: 'fabric', desc: 'Extras factices epsilon.' },
];

function pad(n) {
  return String(n).padStart(8, '0');
}

/** Catalogue : 5 mods (jar + sha1/sha512 calculés dynamiquement). Contenu 100 % déterministe. */
export function buildCatalog() {
  return DEFS.map((d) => {
    const id = d.slug.replace(/-/g, '_');
    const version = `1.${d.n}.0`;
    const info = { id, name: d.title, version, description: d.desc };
    const jar = d.loader === 'fabric' ? fabricJar(info) : forgeJar(info);
    const filename = `${d.slug}-${version}.jar`;
    return {
      projectId: `PRJ${pad(d.n)}`,
      versionId: `VER${pad(d.n)}`,
      slug: d.slug,
      title: d.title,
      description: d.desc,
      author: 'cubelink-fixtures',
      loader: d.loader,
      gameVersion: MC,
      version,
      filename,
      jar,
      sha1: sha1(jar),
      sha512: sha512(jar),
      sha256: sha256(jar),
      downloads: 1000 * (6 - d.n),
      // le mod 5 dépend (requis) du mod 1 : utile pour les tests de dépendances
      deps: d.n === 5 ? ['PRJ' + pad(1)] : [],
    };
  });
}

/** Mod maison : jar valide ABSENT du catalogue (inconnu de Modrinth). Déterministe. */
export function buildHomeMod() {
  const jar = fabricJar({ id: 'homebrew_mod', name: 'Homebrew Mod', version: '0.0.1', description: 'Mod maison factice, absent de Modrinth.' });
  return { filename: 'homebrew-mod-0.0.1.jar', jar, sha1: sha1(jar), sha256: sha256(jar), sha512: sha512(jar) };
}

/** Modpack .mrpack de test (mods 4 et 5 via /cdn + overrides). `base` : URL du serveur. */
export function buildMrpack(catalog, base) {
  const picks = [catalog[3], catalog[4]];
  const index = {
    formatVersion: 1,
    game: 'minecraft',
    versionId: '1.0.0',
    name: 'Cubelink Test Pack',
    summary: 'Pack factice pour les E2E',
    files: picks.map((m) => ({
      path: `mods/${m.filename}`,
      hashes: { sha1: m.sha1, sha512: m.sha512 },
      env: { client: 'required', server: 'required' },
      downloads: [`${base}/cdn/${m.filename}`],
      fileSize: m.jar.length,
    })),
    dependencies: { minecraft: MC, 'fabric-loader': '0.16.5' },
  };
  return buildZip([
    { name: 'modrinth.index.json', data: JSON.stringify(index, null, 2) },
    { name: 'overrides/config/testpack.toml', data: 'greeting = "bonjour"\n' },
    { name: 'overrides/options.txt', data: 'lang:fr_fr\n' },
  ]);
}
