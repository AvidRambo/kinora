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

    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    println!("cargo:rerun-if-env-changed=MPV_PREFIX");
    println!("cargo:rerun-if-env-changed=MPV_DIR");
    if target == "macos" {
        // libmpv from Homebrew while developing; a release carries it inside the app (script/bundle).
        let prefix = std::env::var("MPV_PREFIX").unwrap_or_else(|_| "/opt/homebrew".into());
        println!("cargo:rerun-if-changed=native/video_view.m");
        println!("cargo:rerun-if-changed=native/app_icon.m");
        println!("cargo:rerun-if-changed=native/locale.m");
        println!("cargo:rerun-if-changed=native/power.m");
        cc::Build::new()
            .file("native/video_view.m")
            .file("native/app_icon.m")
            .file("native/locale.m")
            .file("native/power.m")
            .flag("-fobjc-arc")
            .flag("-Wno-deprecated-declarations")
            .include(format!("{prefix}/include"))
            .compile("video_view");
        println!("cargo:rustc-link-search=native={prefix}/lib");
        println!("cargo:rustc-link-lib=dylib=mpv");
        for framework in ["Cocoa", "QuartzCore", "OpenGL", "IOKit"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    } else if target == "windows" {
        // libmpv for Windows (the mpv-dev build: libmpv-2.dll and the mpv.lib made from its mpv.def), in MPV_DIR.
        let dir = std::env::var("MPV_DIR").unwrap_or_else(|_| "C:/build/mpv".into());
        println!("cargo:rustc-link-search=native={dir}");
        println!("cargo:rustc-link-lib=dylib=mpv");
        // The cat, as Kinora.exe's icon (Explorer, the taskbar, the title bar).
        println!("cargo:rerun-if-changed=assets/win/Kinora.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/win/Kinora.ico");
        resource.set("ProductName", "Kinora");
        resource.set("FileDescription", "Kinora");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=the icon was not put into Kinora.exe: {error}");
        }
    }
}
