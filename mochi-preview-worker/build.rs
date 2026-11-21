//! Compile the pinned LibRaw submodule and the Mochi shim into this worker.
//!
//! The source list is read from LibRaw's own `Makefile.dist`, so a LibRaw bump
//! only needs the submodule pointer and `PREVIEW_GENERATOR_VERSION` updated.

use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let libraw = manifest.join("libraw");
    let makefile = libraw.join("Makefile.dist");
    let Ok(makefile_text) = fs::read_to_string(&makefile) else {
        panic!(
            "LibRaw sources are missing; run `git submodule update --init --depth 1 {}`",
            libraw.display()
        );
    };
    // A Windows checkout may turn line endings into CRLF, which hides the
    // blank line that ends the source list.
    let makefile_text = makefile_text.replace("\r\n", "\n");
    let sources = library_sources(&makefile_text, &libraw);
    assert!(
        sources.len() > 50,
        "unexpected LibRaw source list ({} files)",
        sources.len()
    );

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .include(&libraw)
        .files(&sources)
        .file(manifest.join("shim/mochi_libraw.cpp"))
        // LibRaw is slow unoptimized, even in debug builds of the worker.
        .opt_level(2)
        .warnings(false)
        .flag_if_supported("-w")
        .flag_if_supported("-std=c++11");
    // libz-sys builds a static zlib and exports its headers to dependents.
    build.define("USE_ZLIB", None);
    if let Some(include) = std::env::var_os("DEP_Z_INCLUDE") {
        build.include(include);
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        build
            .define("LIBRAW_NODLL", None)
            .define("WIN32", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .flag_if_supported("/EHsc");
    }
    build.compile("mochi_libraw");
    if target_os == "windows" {
        // LibRaw uses Winsock byte-order helpers.
        println!("cargo:rustc-link-lib=ws2_32");
    }

    println!("cargo:rerun-if-changed=shim/mochi_libraw.cpp");
    println!("cargo:rerun-if-changed=libraw/Makefile.dist");
    println!("cargo:rerun-if-changed=libraw/libraw");
    println!("cargo:rerun-if-changed=libraw/src");
}

/// Every `object/NAME.o` in `LIB_OBJECTS`, resolved to `src/**/NAME.cpp`.
fn library_sources(makefile: &str, libraw: &Path) -> Vec<PathBuf> {
    let start = makefile
        .find("LIB_OBJECTS=")
        .expect("Makefile.dist defines LIB_OBJECTS");
    let block = &makefile[start..];
    let end = block.find("\n\n").unwrap_or(block.len());
    let mut all_sources = Vec::new();
    collect_cpp(&libraw.join("src"), &mut all_sources);
    block[..end]
        .split_whitespace()
        .filter_map(|token| {
            let token = token.trim_end_matches('\\');
            token.strip_prefix("object/")?.strip_suffix(".o")
        })
        .map(|name| {
            let file = format!("{name}.cpp");
            let matches: Vec<_> = all_sources
                .iter()
                .filter(|path| path.file_name().is_some_and(|found| found == file.as_str()))
                .collect();
            assert!(
                matches.len() == 1,
                "LibRaw source {file} matched {} files",
                matches.len()
            );
            matches[0].clone()
        })
        .collect()
}

fn collect_cpp(directory: &Path, output: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(directory)
        .expect("LibRaw src directory is readable")
        .map(|entry| entry.expect("LibRaw src entry is readable").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_cpp(&path, output);
        } else if path.extension().is_some_and(|extension| extension == "cpp") {
            output.push(path);
        }
    }
}
