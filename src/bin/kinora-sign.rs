//! Signs Kinora's update.json for a release (script/release); Kinora checks it with the public half (src/update.rs).
//!
//!   kinora-sign keygen KEYFILE     makes a key, writes it to KEYFILE (readable only by you), prints its public half
//!   kinora-sign public KEYFILE     prints the public half
//!   kinora-sign sign KEYFILE FILE  prints FILE's signature

use std::{fs, io::Read as _};

use anyhow::{Context as _, Result, bail, ensure};
use ed25519_dalek::{Signer as _, SigningKey};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", path] => {
            ensure!(!std::path::Path::new(path).exists(), "{path} exists already: a new key would lock out every copy using the old one");
            let mut seed = [0u8; 32];
            fs::File::open("/dev/urandom").context("reading randomness")?.read_exact(&mut seed)?;
            write_private(path, &hex(&seed))?;
            println!("{}", hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()));
        }
        ["public", path] => println!("{}", hex(load(path)?.verifying_key().as_bytes())),
        ["sign", path, file] => {
            let body = fs::read(file).with_context(|| format!("reading {file}"))?;
            println!("{}", hex(&load(path)?.sign(&body).to_bytes()));
        }
        _ => bail!("usage: kinora-sign keygen KEYFILE | public KEYFILE | sign KEYFILE FILE"),
    }
    Ok(())
}

fn load(path: &str) -> Result<SigningKey> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let seed: [u8; 32] = unhex(text.trim())?.try_into().map_err(|_| anyhow::anyhow!("{path} is not a key"))?;
    Ok(SigningKey::from_bytes(&seed))
}

#[cfg(unix)]
fn write_private(path: &str, text: &str) -> Result<()> {
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
    if let Some(parent) = std::path::Path::new(path).parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    writeln!(file, "{text}")?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(_: &str, _: &str) -> Result<()> {
    bail!("make the key on a Mac")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>> {
    ensure!(text.len() % 2 == 0, "not hex");
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).context("not hex")).collect()
}
