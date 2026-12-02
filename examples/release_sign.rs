//! Signs Parcel's update manifest. A maintainer's tool, not part of the app.
//!
//! ```text
//! cargo run --release --example release_sign -- keygen  <key-file>        # new key pair; prints the public key
//! cargo run --release --example release_sign -- public  <key-file>        # prints the public key again
//! cargo run --release --example release_sign -- sign    <key-file> latest.json   # writes latest.json.sig
//! ```
//!
//! The key file holds the private key: keep it out of the repository and back it up. The public key (hex)
//! goes into `UPDATE_KEY` in `src/update.rs`; the app refuses a manifest that this key did not sign.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{rand::SystemRandom, signature::{Ed25519KeyPair, KeyPair}};
use std::{fs, path::Path, process::exit};

fn load(path: &str) -> Ed25519KeyPair {
    let text = fs::read_to_string(path).unwrap_or_else(|e| fail(&format!("Cannot read {path}: {e}")));
    let der = STANDARD.decode(text.trim()).unwrap_or_else(|_| fail("The key file is not a Parcel signing key"));
    Ed25519KeyPair::from_pkcs8(&der).unwrap_or_else(|_| fail("The key file is not a Parcel signing key"))
}

fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn fail(msg: &str) -> ! { eprintln!("{msg}"); exit(1) }

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", file] => {
            if Path::new(file).exists() { fail(&format!("{file} already exists; it is not overwritten")); }
            let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap_or_else(|_| fail("Could not generate a key"));
            fs::write(file, STANDARD.encode(der.as_ref())).unwrap_or_else(|e| fail(&format!("Cannot write {file}: {e}")));
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt as _; let _ = fs::set_permissions(file, fs::Permissions::from_mode(0o600)); }
            println!("Wrote the private key to {file}. Keep it secret and back it up.");
            println!("Public key (UPDATE_KEY in src/update.rs): {}", hex(load(file).public_key().as_ref()));
        }
        ["public", file] => println!("{}", hex(load(file).public_key().as_ref())),
        ["sign", file, manifest] => {
            let data = fs::read(manifest).unwrap_or_else(|e| fail(&format!("Cannot read {manifest}: {e}")));
            let sig = STANDARD.encode(load(file).sign(&data).as_ref());
            let out = format!("{manifest}.sig");
            fs::write(&out, sig).unwrap_or_else(|e| fail(&format!("Cannot write {out}: {e}")));
            println!("Signed {manifest} -> {out}. Upload both files to the release.");
        }
        _ => fail("Usage: release_sign keygen <key-file> | public <key-file> | sign <key-file> <manifest>"),
    }
}
