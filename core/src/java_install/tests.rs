use super::*;
use crate::types::Error;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(super) struct FakeProbe(Option<u32>);
impl JavaProbe for FakeProbe {
    fn probe(&self, _: &Path) -> Option<u32> {
        self.0
    }
}

pub(super) fn fake_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

pub(super) fn jre_zip() -> Vec<u8> {
    let exe = format!("jdk-21.0.5+11-jre/{}", java_exe_rel());
    fake_zip(&[(&exe, b"fake java"), ("jdk-21.0.5+11-jre/release", b"JAVA_VERSION=\"21\"")])
}

pub(super) fn pkg(server: &MockServer, data: &[u8]) -> JrePackage {
    JrePackage {
        url: format!("{}/dl/jre.zip", server.uri()),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
        filename: "jre.zip".into(),
        major: 21,
    }
}

pub(super) async fn serve(server: &MockServer, data: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path("/dl/jre.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data))
        .mount(server)
        .await;
}

pub(super) fn leftovers(root: &Path) -> Vec<String> {
    std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
}

mod install;
mod resolve;
mod targz;
