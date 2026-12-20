//! Puts Nuvio's backend (`backend.env`, not in git) into the build, as the official app does with its
//! `local.properties`; and builds the video view (native/video_view.m) against libmpv.

fn main() {
    println!("cargo:rerun-if-changed=backend.env");
    let text = std::fs::read_to_string("backend.env").unwrap_or_default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            println!("cargo:rustc-env={}={}", key.trim(), value.trim());
        }
    }

    // libmpv from Homebrew while developing; a release bundles it next to the binary (script/bundle).
    let prefix = std::env::var("MPV_PREFIX").unwrap_or_else(|_| "/opt/homebrew".into());
    println!("cargo:rerun-if-changed=native/video_view.m");
    println!("cargo:rerun-if-env-changed=MPV_PREFIX");
    cc::Build::new()
        .file("native/video_view.m")
        .flag("-fobjc-arc")
        .flag("-Wno-deprecated-declarations")
        .include(format!("{prefix}/include"))
        .compile("video_view");
    println!("cargo:rustc-link-search=native={prefix}/lib");
    println!("cargo:rustc-link-lib=dylib=mpv");
    for framework in ["Cocoa", "QuartzCore", "OpenGL"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
