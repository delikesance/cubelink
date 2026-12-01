use super::*;

fn s(v: &str) -> Vec<u8> {
    v.as_bytes().to_vec()
}

fn entry(k: &str, v: Tag) -> (Vec<u8>, Tag) {
    (s(k), v)
}

/// Un compound avec un tag de chaque type, dans un ordre qui n'est pas alphabétique.
fn sample() -> Tag {
    Tag::Compound(vec![
        entry("zByte", Tag::Byte(-3)),
        entry("Short", Tag::Short(-300)),
        entry("Int", Tag::Int(i32::MIN)),
        entry("Long", Tag::Long(i64::MAX)),
        entry("Float", Tag::Float(1.5)),
        entry("Double", Tag::Double(-2.25)),
        entry("Bytes", Tag::ByteArray(vec![1, -1, 127])),
        entry("Str", Tag::String(modified_utf8("Café \u{1F30D} \0"))),
        entry("Ints", Tag::IntArray(vec![1, 2, -3])),
        entry("Longs", Tag::LongArray(vec![i64::MIN, 0])),
        entry("Empty", Tag::List(0, vec![])),
        entry("EmptyTyped", Tag::List(10, vec![])),
        entry(
            "Items",
            Tag::List(
                10,
                vec![Tag::Compound(vec![entry("id", Tag::String(s("minecraft:stone")))]), Tag::Compound(vec![])],
            ),
        ),
        entry("Nested", Tag::List(9, vec![Tag::List(3, vec![Tag::Int(1)]), Tag::List(1, vec![])])),
    ])
}

fn gz(dir: &Path, rel: &str, root: Tag) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    write_gz(&p, &Nbt { name: vec![], root }).unwrap();
}

const UUID: &str = "11111111-2222-3333-4444-555555555555";

#[test]
fn aller_retour_exact_sur_tous_les_types() {
    let nbt = Nbt { name: s("racine"), root: sample() };
    let bytes = to_bytes(&nbt).unwrap();
    let back = parse(&bytes).unwrap();
    assert_eq!(back, nbt);
    assert_eq!(to_bytes(&back).unwrap(), bytes, "mêmes octets : ordre et types conservés");
}

#[test]
fn utf8_modifie_nul_et_hors_plan_de_base() {
    assert_eq!(modified_utf8("a\0b"), vec![b'a', 0xC0, 0x80, b'b']);
    // U+1F30D : paire de substitution D83C DF0D, trois octets par moitié.
    assert_eq!(modified_utf8("\u{1F30D}"), vec![0xED, 0xA0, 0xBC, 0xED, 0xBC, 0x8D]);
    assert_eq!(modified_utf8("é"), "é".as_bytes());
}

#[test]
fn fichier_abime_ou_piege_refuse_sans_panique() {
    let good = to_bytes(&Nbt { name: vec![], root: sample() }).unwrap();
    for cut in 0..good.len() {
        assert!(parse(&good[..cut]).is_err(), "tronqué à {cut}");
    }
    let mut extra = good.clone();
    extra.push(0);
    assert!(parse(&extra).is_err(), "octets en trop");
    // Tableau d'entiers annonçant 2 milliards d'éléments : refus sans réserver la mémoire.
    let mut huge = vec![10, 0, 0, 11, 0, 1, b'a', 0x7F, 0xFF, 0xFF, 0xFF, 0];
    assert!(parse(&huge).is_err());
    huge[0] = 3;
    assert!(parse(&huge).is_err(), "racine qui n'est pas un compound");
    // Imbrication sans fin.
    let mut deep = vec![10, 0, 0];
    for _ in 0..(MAX_DEPTH + 10) {
        deep.extend_from_slice(&[10, 0, 1, b'a']);
    }
    assert!(parse(&deep).is_err());
}

fn world(dir: &Path, with_player: bool) -> Tag {
    let player = Tag::Compound(vec![
        entry("Pos", Tag::List(6, vec![Tag::Double(1.0), Tag::Double(64.0), Tag::Double(-3.0)])),
        entry("XpLevel", Tag::Int(7)),
    ]);
    let level = Tag::Compound(vec![entry(
        "Data",
        Tag::Compound(vec![
            entry("LevelName", Tag::String(s("Ancien nom"))),
            entry("modded_thing", Tag::Compound(vec![entry("x", Tag::Long(42))])),
            entry("DataVersion", Tag::Int(4189)),
        ]),
    )]);
    gz(dir, LEVEL_DAT, level);
    if with_player {
        gz(dir, &format!("playerdata/{UUID}.dat"), player.clone());
    }
    player
}

#[test]
fn le_joueur_passe_dans_data_player_et_le_reste_est_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let player = world(tmp.path(), true);
    let r = prepare_solo_world(tmp.path(), "Mon monde (export du groupe)", Some(UUID)).unwrap();
    assert!(r.has_player);
    let mut level = read_gz(&tmp.path().join(LEVEL_DAT)).unwrap();
    let Tag::Compound(data) = level.root.get_mut("Data").unwrap().clone() else { panic!("Data") };
    let names: Vec<&[u8]> = data.iter().map(|(k, _)| k.as_slice()).collect();
    // Ordre conservé : LevelName reste à sa place, Player est ajouté à la fin.
    assert_eq!(names, [b"LevelName".as_slice(), b"modded_thing", b"DataVersion", b"Player"]);
    assert_eq!(
        level.root.get_mut("Data").unwrap().get_mut("LevelName"),
        Some(&mut Tag::String(s("Mon monde (export du groupe)")))
    );
    assert_eq!(level.root.get_mut("Data").unwrap().get_mut("Player"), Some(&mut player.clone()));
    assert_eq!(
        level.root.get_mut("Data").unwrap().get_mut("modded_thing"),
        Some(&mut Tag::Compound(vec![entry("x", Tag::Long(42))]))
    );
    // Le fichier du joueur reste en place, et aucun fichier temporaire ne traîne.
    assert!(tmp.path().join(format!("playerdata/{UUID}.dat")).is_file());
    assert!(!tmp.path().join("level.dat.cubelink-tmp").exists());
}

#[test]
fn joueur_deja_dans_level_dat_remplace() {
    let tmp = tempfile::tempdir().unwrap();
    let player = world(tmp.path(), true);
    // Un premier passage, puis un second avec un autre joueur dans le fichier : Player est remplacé, pas doublé.
    prepare_solo_world(tmp.path(), "A", Some(UUID)).unwrap();
    let newer = Tag::Compound(vec![entry("XpLevel", Tag::Int(99))]);
    gz(tmp.path(), &format!("playerdata/{UUID}.dat"), newer.clone());
    prepare_solo_world(tmp.path(), "B", Some(UUID)).unwrap();
    let mut level = read_gz(&tmp.path().join(LEVEL_DAT)).unwrap();
    let Tag::Compound(data) = level.root.get_mut("Data").unwrap().clone() else { panic!("Data") };
    assert_eq!(data.iter().filter(|(k, _)| k == b"Player").count(), 1);
    assert_eq!(level.root.get_mut("Data").unwrap().get_mut("Player"), Some(&mut newer.clone()));
    assert_ne!(newer, player);
}

#[test]
fn sans_fichier_joueur_le_monde_est_renomme_sans_player() {
    let tmp = tempfile::tempdir().unwrap();
    world(tmp.path(), false);
    let r = prepare_solo_world(tmp.path(), "Sans joueur", Some(UUID)).unwrap();
    assert!(!r.has_player);
    let mut level = read_gz(&tmp.path().join(LEVEL_DAT)).unwrap();
    assert!(level.root.get_mut("Data").unwrap().get_mut("Player").is_none());
    assert_eq!(level.root.get_mut("Data").unwrap().get_mut("LevelName"), Some(&mut Tag::String(s("Sans joueur"))));
    // Pas d'UUID du tout (compte absent) : même résultat.
    assert!(!prepare_solo_world(tmp.path(), "Sans joueur", None).unwrap().has_player);
}

#[test]
fn uuid_qui_n_en_est_pas_un_n_ouvre_aucun_fichier() {
    let tmp = tempfile::tempdir().unwrap();
    world(tmp.path(), true);
    for bad in ["../level", "", "1111", "zzzzzzzz-2222-3333-4444-555555555555", "11111111222233334444555555555555"] {
        assert!(!prepare_solo_world(tmp.path(), "N", Some(bad)).unwrap().has_player, "{bad}");
    }
}

#[test]
fn fichier_joueur_corrompu_ou_level_dat_illisible_laisse_level_dat_intact() {
    let tmp = tempfile::tempdir().unwrap();
    world(tmp.path(), false);
    fs::create_dir_all(tmp.path().join("playerdata")).unwrap();
    fs::write(tmp.path().join(format!("playerdata/{UUID}.dat")), b"pas du gzip").unwrap();
    let before = fs::read(tmp.path().join(LEVEL_DAT)).unwrap();
    assert!(prepare_solo_world(tmp.path(), "N", Some(UUID)).is_err());
    assert_eq!(fs::read(tmp.path().join(LEVEL_DAT)).unwrap(), before, "level.dat n'a pas bougé");
    assert!(!tmp.path().join("level.dat.cubelink-tmp").exists());
    fs::write(tmp.path().join(LEVEL_DAT), b"abime").unwrap();
    assert!(prepare_solo_world(tmp.path(), "N", None).is_err());
    assert_eq!(fs::read(tmp.path().join(LEVEL_DAT)).unwrap(), b"abime");
}

#[test]
fn uuid_avec_tirets() {
    assert_eq!(dashed_uuid("11111111222233334444555555555555").as_deref(), Some(UUID));
    assert_eq!(dashed_uuid("11111111-2222-3333-4444-555555555555").as_deref(), Some(UUID));
    assert_eq!(
        dashed_uuid("ABCDEFAB-2222-3333-4444-555555555555").as_deref(),
        Some("abcdefab-2222-3333-4444-555555555555")
    );
    assert_eq!(dashed_uuid("pas un uuid"), None);
}
