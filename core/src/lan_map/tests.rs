use super::*;
use crate::mojang::versions::{sha1_hex, DownloadInfo};
use crate::types::Error;
use std::path::PathBuf;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PG: &str = "\
# compiler: test
net.minecraft.client.Minecraft -> fgi:
    net.minecraft.client.player.LocalPlayer player -> t
    1:1:net.minecraft.client.Minecraft getInstance() -> V
    10:12:net.minecraft.client.server.IntegratedServer getSingleplayerServer():55:57 -> W
    5:5:int unrelated() -> V
net.minecraft.client.server.IntegratedServer -> ghi:
    1:3:boolean publishServer(net.minecraft.world.level.GameType,boolean,int) -> a
    4:4:boolean isPublished() -> r
net.minecraft.server.MinecraftServer -> jkl:
    1:1:net.minecraft.world.level.GameType getDefaultGameType() -> s
net.minecraft.util.thread.BlockableEventLoop -> mno:
    1:1:void execute(java.lang.Runnable) -> g
net.minecraft.client.player.LocalPlayer -> pqr:
net.minecraft.world.level.GameType -> stu:
";

// Intermédiaire v2 : Minecraft.getInstance renommé, `execute` non listé (méthode d'interface).
const TINY2: &str = "tiny\t2\t0\tofficial\tintermediary\n\
c\tfgi\tnet/minecraft/class_310\n\
\tm\t()Lfgi;\tV\tmethod_1551\n\
\tm\t()Lghi;\tW\tmethod_1576\n\
\tf\tLpqr;\tt\tfield_1724\n\
c\tghi\tnet/minecraft/class_1132\n\
\tm\t(Lstu;ZI)Z\ta\tmethod_1587\n\
\tm\t()Z\tr\tmethod_1594\n\
c\tjkl\tnet/minecraft/class_1132x\n\
\tm\t()Lstu;\ts\tmethod_3790\n\
c\tmno\tnet/minecraft/class_1255\n\
c\tpqr\tnet/minecraft/class_746\n\
c\tstu\tnet/minecraft/class_1934\n";

const TINY1: &str = "v1\tofficial\tintermediary\n\
CLASS\tfgi\tnet/minecraft/class_310\n\
METHOD\tfgi\t()Lfgi;\tV\tmethod_1551\n\
METHOD\tfgi\t()Lghi;\tW\tmethod_1576\n\
FIELD\tfgi\tLpqr;\tt\tfield_1724\n\
CLASS\tghi\tnet/minecraft/class_1132\n\
METHOD\tghi\t(Lstu;ZI)Z\ta\tmethod_1587\n\
METHOD\tghi\t()Z\tr\tmethod_1594\n\
CLASS\tjkl\tnet/minecraft/class_1132x\n\
METHOD\tjkl\t()Lstu;\ts\tmethod_3790\n\
CLASS\tmno\tnet/minecraft/class_1255\n\
CLASS\tpqr\tnet/minecraft/class_746\n\
CLASS\tstu\tnet/minecraft/class_1934\n";

const SRG_OK: &str = "# cubelink-lanmap srg
C minecraft net.minecraft.client.Minecraft
C integrated net.minecraft.server.integrated.IntegratedServer
M mc.getInstance func_71410_x 0 net.minecraft.client.Minecraft
M mc.getSingleplayerServer func_71401_C 0 net.minecraft.server.integrated.IntegratedServer
F mc.player field_71439_g
M is.shareToLan func_71206_a 2 java.lang.String
M is.isPublished func_71344_c 0 boolean
M server.getDefaultGameType func_71265_f 0 net.minecraft.world.GameType
M mc.schedule func_152344_a 1 com.google.common.util.concurrent.ListenableFuture
";

#[test]
fn validation_de_table_srg() {
    assert_eq!(validate_srg_table(SRG_OK), Ok(()));
    assert!(validate_srg_table(&SRG_OK.replace("# cubelink-lanmap srg\n", "")).is_err());
    assert!(validate_srg_table(&SRG_OK.replace("func_71206_a 2", "func_71206_a deux")).is_err());
    assert!(validate_srg_table(&SRG_OK.replace("F mc.player field_71439_g\n", "")).is_err());
    assert!(validate_srg_table(&SRG_OK.replace("M mc.schedule", "M mc.autre")).is_err());
    assert!(validate_srg_table(&SRG_OK.replace("C integrated", "C autre")).is_err());
    assert!(validate_srg_table(&format!("{SRG_OK}X inconnu\n")).is_err());
    // un champ n'est pas une méthode
    assert!(validate_srg_table(&SRG_OK.replace("F mc.player field_71439_g", "M mc.player field_71439_g 0 x")).is_err());
}

/// Toutes les tables embarquées (fournies par T3) doivent respecter le format.
#[test]
fn tables_embarquees_valides() {
    for (v, t) in SRG_TABLES {
        validate_srg_table(t).unwrap_or_else(|e| panic!("table {v} : {e}"));
        assert!(is_legacy(v), "{v} n'est pas legacy");
    }
}

#[test]
fn legacy_et_choix_du_runtime() {
    use crate::types::Loader;
    for v in ["1.7.10", "1.8.9", "1.12.2", "1.12"] {
        assert!(is_legacy(v), "{v}");
    }
    for v in ["1.13", "1.14.4", "1.21.1", "26.1", "24w14a", ""] {
        assert!(!is_legacy(v), "{v}");
    }
    assert_eq!(pick_runtime(Loader::Forge, "1.20.1", true), None);
    assert_eq!(pick_runtime(Loader::NeoForge, "1.21.1", true), None);
    assert_eq!(pick_runtime(Loader::Vanilla, "1.21.1", true), Some(Runtime::Official));
    assert_eq!(pick_runtime(Loader::Vanilla, "26.1", false), None);
    assert_eq!(pick_runtime(Loader::Fabric, "1.21.1", true), Some(Runtime::Intermediary));
    assert_eq!(pick_runtime(Loader::Quilt, "1.21.1", true), Some(Runtime::Intermediary));
    // legacy : Srg seulement si une table existe ; jamais Official/Intermediary
    assert_eq!(pick_runtime(Loader::Forge, "1.12.2", false), srg_table("1.12.2").map(|_| Runtime::Srg));
    assert_eq!(pick_runtime(Loader::Forge, "1.5.2", false), None);
    assert_eq!(pick_runtime(Loader::Fabric, "1.12.2", false), None);
    assert_eq!(pick_runtime(Loader::Vanilla, "1.12.2", false), None);
}

#[test]
fn copie_de_la_table_srg_dans_le_cache() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(ensure_srg_map(dir.path(), "0.0.0").unwrap(), None);
    if let Some((v, t)) = SRG_TABLES.first() {
        let p = ensure_srg_map(dir.path(), v).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), *t);
        assert_eq!(ensure_srg_map(dir.path(), v).unwrap(), Some(p));
    }
}

#[test]
fn version_java_du_jar() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mk = |name: &str, major: u16| {
        let p = dir.path().join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        z.start_file("app/cubelink/agent/LanAgent.class", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(&[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, (major >> 8) as u8, major as u8]).unwrap();
        z.finish().unwrap();
        p
    };
    assert_eq!(jar_min_java(&mk("j8.jar", 52)), 8);
    assert_eq!(jar_min_java(&mk("j17.jar", 61)), 17);
    assert_eq!(jar_min_java(&dir.path().join("absent.jar")), 17);
}

#[test]
fn srg_refuse_proguard() {
    assert!(build_lanmap(PG, None, Runtime::Srg).is_err());
}

#[test]
fn noms_obfusques() {
    let m = build_lanmap(PG, None, Runtime::Official).unwrap();
    assert!(m.starts_with("# cubelink-lanmap official\n"));
    for l in [
        "C minecraft fgi",
        "C integrated ghi",
        "M mc.getInstance V 0 fgi",
        "M mc.getSingleplayerServer W 0 ghi",
        "F mc.player t",
        "M is.publishServer a 3 boolean",
        "M is.isPublished r 0 boolean",
        "M server.getDefaultGameType s 0 stu",
        "M loop.execute g 1 void",
    ] {
        assert!(m.lines().any(|x| x == l), "{l}\n{m}");
    }
}

#[test]
fn noms_intermediary_v2_et_v1() {
    for tiny in [TINY2, TINY1] {
        let m = build_lanmap(PG, Some(tiny), Runtime::Intermediary).unwrap();
        for l in [
            "C minecraft net.minecraft.class_310",
            "C integrated net.minecraft.class_1132",
            "M mc.getInstance method_1551 0 net.minecraft.class_310",
            "M mc.getSingleplayerServer method_1576 0 net.minecraft.class_1132",
            "F mc.player field_1724",
            "M is.publishServer method_1587 3 boolean",
            "M is.isPublished method_1594 0 boolean",
            "M server.getDefaultGameType method_3790 0 net.minecraft.class_1934",
            // non listé dans le tiny : le nom officiel est conservé
            "M loop.execute g 1 void",
        ] {
            assert!(m.lines().any(|x| x == l), "{l}\n{m}");
        }
    }
}

/// Intermediary déclare `publishServer`/`isPublished` sur `MinecraftServer` (IntegratedServer hérite).
#[test]
fn methodes_declarees_sur_minecraft_server() {
    let pg = "net.minecraft.client.Minecraft -> fgi:
    net.minecraft.client.player.LocalPlayer player -> t
    1:1:net.minecraft.client.Minecraft getInstance() -> V
    1:1:net.minecraft.client.server.IntegratedServer getSingleplayerServer() -> W
net.minecraft.client.server.IntegratedServer -> ghi:
net.minecraft.server.MinecraftServer -> jkl:
    1:3:boolean publishServer(net.minecraft.world.level.GameType,boolean,int) -> a
    4:4:boolean isPublished() -> r
    1:1:net.minecraft.world.level.GameType getDefaultGameType() -> s
net.minecraft.util.thread.BlockableEventLoop -> mno:
    1:1:void execute(java.lang.Runnable) -> g
net.minecraft.client.player.LocalPlayer -> pqr:
net.minecraft.world.level.GameType -> stu:
";
    let tiny = "tiny	2	0	official	intermediary
c	fgi	net/minecraft/class_310
	m	()Lfgi;	V	method_1551
	m	()Lghi;	W	method_1576
	f	Lpqr;	t	field_1724
c	ghi	net/minecraft/class_1132
c	jkl	net/minecraft/class_1131
	m	(Lstu;ZI)Z	a	method_3763
	m	()Z	r	method_3860
	m	()Lstu;	s	method_3790
c	pqr	net/minecraft/class_746
c	stu	net/minecraft/class_1934
";
    let m = build_lanmap(pg, Some(tiny), Runtime::Intermediary).unwrap();
    assert!(m.lines().any(|l| l == "M is.publishServer method_3763 3 boolean"), "{m}");
    assert!(m.lines().any(|l| l == "M is.isPublished method_3860 0 boolean"), "{m}");
}

#[test]
fn erreurs_claires() {
    assert!(build_lanmap(PG, None, Runtime::Intermediary).is_err());
    assert!(build_lanmap("net.minecraft.client.Minecraft -> a:\n", None, Runtime::Official).is_err());
    assert!(build_lanmap(PG, Some("n'importe quoi"), Runtime::Intermediary).is_err());
}

#[tokio::test]
async fn telechargement_verifie_puis_cache() {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/client.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(PG))
        .expect(1)
        .mount(&srv)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let info =
        DownloadInfo { url: format!("{}/client.txt", srv.uri()), sha1: sha1_hex(PG.as_bytes()), size: PG.len() as u64 };
    let http = reqwest::Client::new();
    let p = ensure_lanmap(dir.path(), &http, "1.21.1", Runtime::Official, &info, None).await.unwrap();
    assert!(std::fs::read_to_string(&p).unwrap().contains("C minecraft fgi"));
    // Second appel : cache, aucune requête (expect(1)).
    let p2 = ensure_lanmap(dir.path(), &http, "1.21.1", Runtime::Official, &info, None).await.unwrap();
    assert_eq!(p, p2);
}

#[tokio::test]
async fn sha1_invalide_et_http_404() {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/client.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(PG))
        .mount(&srv)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let bad = DownloadInfo { url: format!("{}/client.txt", srv.uri()), sha1: "0".repeat(40), size: 1 };
    let e = ensure_lanmap(dir.path(), &http, "1.21.1", Runtime::Official, &bad, None).await.unwrap_err();
    assert!(matches!(e, Error::Integrity { .. }), "{e:?}");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none(), "rien en cache après un échec");
    let missing = DownloadInfo { url: format!("{}/absent", srv.uri()), sha1: "0".repeat(40), size: 1 };
    assert!(matches!(
        ensure_lanmap(dir.path(), &http, "1.21.1", Runtime::Official, &missing, None).await,
        Err(Error::Network(_))
    ));
}

/// Outil de vérification manuelle (`cargo test -p cubelink-core lan_map::tests::reel -- --ignored --nocapture`) :
/// CUBELINK_LANMAP_VERSION_JSON, CUBELINK_LANMAP_DIR, CUBELINK_LANMAP_RUNTIME (official|intermediary),
/// CUBELINK_LANMAP_INTERMEDIARY (jar, pour intermediary). Affiche le chemin du fichier produit.
#[tokio::test]
#[ignore]
async fn reel() {
    let v: crate::mojang::versions::VersionJson =
        serde_json::from_slice(&std::fs::read(std::env::var("CUBELINK_LANMAP_VERSION_JSON").unwrap()).unwrap())
            .unwrap();
    let dl = v.downloads.client_mappings.expect("client_mappings absent");
    let rt = if std::env::var("CUBELINK_LANMAP_RUNTIME").unwrap() == "intermediary" {
        Runtime::Intermediary
    } else {
        Runtime::Official
    };
    let jar = std::env::var("CUBELINK_LANMAP_INTERMEDIARY").ok().map(PathBuf::from);
    let dir = PathBuf::from(std::env::var("CUBELINK_LANMAP_DIR").unwrap());
    let p = ensure_lanmap(&dir, &reqwest::Client::new(), &v.id, rt, &dl, jar.as_deref()).await.unwrap();
    println!("LANMAP={}", p.display());
    println!("{}", std::fs::read_to_string(&p).unwrap());
}
