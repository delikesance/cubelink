//! Code ami `mcl2-…` : **le seul format de code ami**. Il porte la clé publique de l'appareil et un **jeton aléatoire
//! révocable**, et jamais aucune adresse : les adresses d'un ami se retrouvent par sa clé (DHT Mainline, voir
//! [`crate::dht`]). L'hôte ne laisse entrer de NOUVELLE demande d'ami que si elle porte son jeton courant, et « Générer
//! un nouveau code » le renouvelle (les anciens codes ne servent plus à rien). Le jeton n'authentifie rien (le code se
//! partage, l'identité est prouvée par les signatures) : il sert à couper les anciens codes diffusés.
//!
//! Format binaire (avant encodage) : `clé publique(32) | jeton court(6) | CRC-16 BE(2)`, soit 40 octets ; base32
//! minuscule sans bourrage (64 caractères), groupes de 8 séparés par `-`, préfixe `mcl2-`. Les anciens codes `mcl1-`
//! (qui portaient des adresses) sont refusés avec un message dédié.
//!
//! Lien : `cubelink://add/<code>` (voir [`encode_link`]). [`parse`] lit aussi l'ancien `launcher://add/<code>`.

use core_lib::types::{Error, Result};
use data_encoding::BASE32_NOPAD;

const PREFIX: &str = "mcl2-";
/// Préfixe des anciens codes, qui portaient des adresses : reconnus pour un message clair, jamais acceptés.
const OLD_PREFIX: &str = "mcl1-";
/// Schéma propre de Cubelink, enregistré auprès du système (« Copier mon lien », clic sur un lien reçu).
pub const LINK_SCHEME: &str = "cubelink";
/// Préfixe du lien ami produit : `cubelink://add/<code>`.
pub const LINK_PREFIX: &str = "cubelink://add/";
/// Ancien préfixe, trop générique pour être enregistré : toujours **lu**, jamais produit.
const LEGACY_LINK_PREFIX: &str = "launcher://add/";
/// Longueur du jeton, en octets (champ du protocole d'ajout d'ami).
pub const TOKEN_LEN: usize = 16;
/// Octets significatifs du jeton (le reste vaut zéro). 48 bits suffisent : le jeton coupe les anciens codes diffusés,
/// il n'authentifie rien.
pub const SHORT_TOKEN_LEN: usize = 6;
/// Clé (32) + jeton court (6) + CRC-16 (2) : 40 octets, soit exactement 64 caractères base32 sans bourrage.
const RAW_LEN: usize = 32 + SHORT_TOKEN_LEN + 2;
/// Taille des groupes du code affiché.
const GROUP: usize = 8;
/// Borne de l'entrée lue, en caractères (au-delà : refusée sans analyse).
const MAX_INPUT_LEN: usize = 1024;
/// Jeton aléatoire d'un code ami.
pub type Token = [u8; TOKEN_LEN];
/// Message affiché pour un code d'une ancienne version (`mcl1-`).
pub const LEGACY_CODE_MSG: &str = "Ce code ami vient d'une ancienne version de Cubelink : demande à ton ami de mettre l'application à jour, puis de te renvoyer son code (il commence par mcl2-).";
/// Message affiché pour un code d'une version plus récente que la nôtre.
pub const NEWER_CODE_MSG: &str =
    "Ce code ami vient d'une version plus récente de Cubelink : mets l'application à jour.";

/// Contenu d'un code ami : la clé publique de l'appareil et son jeton courant. Rien d'autre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendCodePayload {
    pub public_key: [u8; 32],
    pub token: Token,
}

/// CRC-16/CCITT-FALSE : détecte toute erreur de frappe sur un caractère (rafale de 16 bits au plus).
fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// Génère un jeton aléatoire neuf (voir [`SHORT_TOKEN_LEN`]).
pub fn new_token() -> Token {
    use rand::Rng;
    let mut t = [0u8; TOKEN_LEN];
    rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut t[..SHORT_TOKEN_LEN]);
    t
}

/// Vrai si le jeton tient dans un code (octets au-delà de [`SHORT_TOKEN_LEN`] nuls). Un ancien jeton long ne tient
/// pas : il est remplacé au démarrage.
pub fn is_short_token(t: &Token) -> bool {
    t[SHORT_TOKEN_LEN..].iter().all(|&b| b == 0)
}

/// Compare deux jetons en temps constant.
pub fn token_eq(a: &Token, b: &Token) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Encode un code ami. Seuls les [`SHORT_TOKEN_LEN`] premiers octets du jeton sont écrits.
pub fn encode(p: &FriendCodePayload) -> String {
    let mut buf = Vec::with_capacity(RAW_LEN);
    buf.extend_from_slice(&p.public_key);
    buf.extend_from_slice(&p.token[..SHORT_TOKEN_LEN]);
    let crc = crc16(&buf);
    buf.extend_from_slice(&crc.to_be_bytes());
    let raw = BASE32_NOPAD.encode(&buf).to_ascii_lowercase();
    let groups: Vec<&str> =
        raw.as_bytes().chunks(GROUP).map(|c| std::str::from_utf8(c).expect("base32 ascii")).collect();
    format!("{PREFIX}{}", groups.join("-"))
}

/// Lien partageable `cubelink://add/<code>` : le même code, précédé du schéma enregistré auprès du système.
/// Il porte le même jeton que le code : « Générer un nouveau code » invalide aussi les anciens liens.
pub fn encode_link(p: &FriendCodePayload) -> String {
    format!("{LINK_PREFIX}{}", encode(p))
}

fn invalid(msg: &str) -> Error {
    Error::Invalid(format!("code ami : {msg}"))
}

/// Pur : vrai pour `mclN-` avec N > 2 (code d'une version plus récente).
fn is_newer_prefix(s: &str) -> bool {
    s.strip_prefix("mcl")
        .and_then(|r| r.split_once('-'))
        .and_then(|(v, _)| v.parse::<u32>().ok())
        .is_some_and(|v| v > 2)
}

fn decode_body(body: &str) -> Result<FriendCodePayload> {
    let body: String = body.chars().filter(|&c| c != '-').collect();
    if !body.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')) {
        return Err(invalid("caractère hors alphabet"));
    }
    let bytes = BASE32_NOPAD.decode(body.to_ascii_uppercase().as_bytes()).map_err(|_| invalid("base32 invalide"))?;
    if bytes.len() != RAW_LEN {
        return Err(invalid(if bytes.len() < RAW_LEN { "données tronquées" } else { "trop long" }));
    }
    let (data, crc_bytes) = bytes.split_at(RAW_LEN - 2);
    if crc16(data).to_be_bytes() != crc_bytes {
        return Err(invalid("somme de contrôle fausse"));
    }
    let public_key: [u8; 32] = data[..32].try_into().expect("32 octets");
    let mut token = [0u8; TOKEN_LEN];
    token[..SHORT_TOKEN_LEN].copy_from_slice(&data[32..]);
    Ok(FriendCodePayload { public_key, token })
}

/// Parse tolérant : majuscules, espaces, retours à la ligne, tirets en trop, préfixe `cubelink://add/`
/// (ou l'ancien `launcher://add/`) et `/` final que le système ou le navigateur ajoute parfois à un lien.
pub fn parse(input: &str) -> Result<FriendCodePayload> {
    if input.len() > 4 * MAX_INPUT_LEN {
        return Err(invalid("trop long"));
    }
    let mut s: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    s.make_ascii_lowercase();
    let s = s.strip_prefix(LINK_PREFIX).or_else(|| s.strip_prefix(LEGACY_LINK_PREFIX)).unwrap_or(&s);
    let s = s.strip_suffix('/').unwrap_or(s);
    if s.len() > MAX_INPUT_LEN {
        return Err(invalid("trop long"));
    }
    if let Some(body) = s.strip_prefix(PREFIX) {
        return decode_body(body);
    }
    if s.starts_with(OLD_PREFIX) {
        return Err(Error::Invalid(LEGACY_CODE_MSG.into()));
    }
    if is_newer_prefix(s) {
        return Err(Error::Invalid(NEWER_CODE_MSG.into()));
    }
    Err(invalid("préfixe mcl2- attendu"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample() -> FriendCodePayload {
        let mut token = [0u8; TOKEN_LEN];
        token[..SHORT_TOKEN_LEN].copy_from_slice(&[9, 8, 7, 6, 5, 4]);
        FriendCodePayload { public_key: [7; 32], token }
    }

    #[test]
    fn code_court_et_aller_retour() {
        let p = sample();
        let c = encode(&p);
        assert!(c.starts_with("mcl2-"), "{c}");
        let body: String = c[5..].chars().filter(|&ch| ch != '-').collect();
        assert_eq!(body.len(), 64, "clé (32) + jeton (6) + CRC-16 (2) = 40 octets = 64 caractères : {c}");
        assert_eq!(c.len(), 5 + 64 + 7, "{c}");
        // Vecteur figé (repris par e2e/linux/friend-link-real.mjs) : le format ne change pas sans le voir.
        assert_eq!(c, "mcl2-a4dqobyh-a4dqobyh-a4dqobyh-a4dqobyh-a4dqobyh-a4dqobyh-a4dqscah-aycqio53");
        assert_eq!(parse(&c).unwrap(), p);
    }

    #[test]
    fn lecture_tolerante() {
        let p = sample();
        let c = encode(&p);
        assert_eq!(parse(&c.to_uppercase()).unwrap(), p);
        assert_eq!(parse(&format!("  {}\r\n", c.replace('-', "- \n"))).unwrap(), p);
        assert_eq!(parse(&c.replace('-', "--")).unwrap(), p);
        assert_eq!(parse(&format!("mcl2-{}", c[5..].replace('-', ""))).unwrap(), p);
    }

    #[test]
    fn lien_et_ancien_schema() {
        let p = sample();
        let link = encode_link(&p);
        assert_eq!(link, format!("cubelink://add/{}", encode(&p)));
        assert_eq!(parse(&link).unwrap(), p);
        assert_eq!(parse(&format!("{link}/")).unwrap(), p);
        assert_eq!(parse(&link.to_uppercase()).unwrap(), p);
        assert_eq!(parse(&format!("launcher://add/{}", encode(&p))).unwrap(), p);
    }

    #[test]
    fn lien_d_un_autre_schema_ou_action_refuse() {
        let c = encode(&sample());
        for bad in [
            format!("https://add/{c}"),
            format!("cubelink://evil/{c}"),
            format!("cubelink://add/x/{c}"),
            format!("cubelink://{c}"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ancien_code_mcl1_refuse_avec_message_dedie() {
        for old in ["mcl1-aaaa-bbbb", "MCL1-gaydamrqgayc2mbrgm2tqmjvgq4dambqgayd", "cubelink://add/mcl1-abcd"] {
            match parse(old) {
                Err(Error::Invalid(m)) => assert_eq!(m, LEGACY_CODE_MSG),
                r => panic!("{old} : {r:?}"),
            }
        }
    }

    #[test]
    fn code_d_une_version_plus_recente() {
        match parse("mcl3-aaaa") {
            Err(Error::Invalid(m)) => assert_eq!(m, NEWER_CODE_MSG),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn refus() {
        let c = encode(&sample());
        let body: String = c[5..].chars().filter(|&ch| ch != '-').collect();
        assert!(parse("").is_err());
        assert!(parse("abc").is_err());
        assert!(parse(&format!("mcl2-{}", &body[..63])).is_err(), "tronqué");
        assert!(parse(&format!("mcl2-{body}aa")).is_err(), "trop long");
        assert!(parse(&format!("mcl2-{}", "a".repeat(64))).is_err(), "somme de contrôle");
        assert!(parse(&format!("{c}!")).is_err());
        assert!(parse(&format!("mcl2-{}", "a".repeat(5000))).is_err());
    }

    #[test]
    fn le_jeton_fait_partie_du_code() {
        let a = sample();
        let mut t = [0u8; TOKEN_LEN];
        t[..SHORT_TOKEN_LEN].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let b = FriendCodePayload { token: t, ..sample() };
        assert_ne!(encode(&a), encode(&b));
        assert_eq!(parse(&encode(&b)).unwrap().token, t);
        assert!(token_eq(&a.token, &sample().token));
        assert!(!token_eq(&a.token, &b.token));
    }

    #[test]
    fn jetons_neufs_courts_et_differents() {
        let t = new_token();
        assert!(is_short_token(&t));
        assert_ne!(t, new_token());
        assert!(!is_short_token(&[3; TOKEN_LEN]));
    }

    #[test]
    fn crc16_vecteur_connu() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    proptest! {
        #[test]
        fn aller_retour(key in any::<[u8; 32]>(), tok in any::<[u8; SHORT_TOKEN_LEN]>()) {
            let mut token = [0u8; TOKEN_LEN];
            token[..SHORT_TOKEN_LEN].copy_from_slice(&tok);
            let p = FriendCodePayload { public_key: key, token };
            prop_assert_eq!(parse(&encode(&p)).unwrap(), p.clone());
            prop_assert_eq!(parse(&encode_link(&p)).unwrap(), p);
        }

        #[test]
        fn caractere_modifie_refuse(key in any::<[u8; 32]>(), tok in any::<[u8; SHORT_TOKEN_LEN]>(), idx in 0usize..64, repl in 0usize..32) {
            let mut token = [0u8; TOKEN_LEN];
            token[..SHORT_TOKEN_LEN].copy_from_slice(&tok);
            let code = encode(&FriendCodePayload { public_key: key, token });
            let mut body: Vec<char> = code[5..].chars().filter(|&c| c != '-').collect();
            let alphabet: Vec<char> = "abcdefghijklmnopqrstuvwxyz234567".chars().collect();
            let mut new = alphabet[repl];
            if new == body[idx] { new = alphabet[(repl + 1) % 32]; }
            body[idx] = new;
            let modified = format!("mcl2-{}", body.into_iter().collect::<String>());
            prop_assert!(parse(&modified).is_err());
        }

        #[test]
        fn aucune_panique_sur_entree_quelconque(s in "\\PC{0,300}") {
            let _ = parse(&s);
        }

        #[test]
        fn aucune_panique_sur_bruit_prefixe(s in "[a-z2-7-]{0,300}") {
            let _ = parse(&format!("mcl2-{s}"));
        }
    }
}
