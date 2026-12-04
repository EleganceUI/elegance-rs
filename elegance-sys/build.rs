// Links Elegance: the prebuilt library Elegance publishes for the pinned commit when there is one
// for the target (build_prebuilt.rs: static C API, Elegance and dependency archives, no C++
// toolchain needed), else Elegance's C API (its c/ folder) built here against an Elegance build
// tree.
//
// From source, Elegance is linked statically, from a static build (the dev-release-static preset):
// the app is one executable plus the DLLs Elegance's dependencies come in. The `dynamic` feature
// links elegance.dll from a shared build (dev-release) instead, which the preview host and hot
// reload need: a views module and the host it loads into must share one Elegance.
//
// ELEGANCE_ROOT               the Elegance source tree (default: ../../elegance, a checkout beside this
//                             workspace; without one, a clone of github.com/EleganceUI/elegance, see below)
// ELEGANCE_GIT_REF            the commit, branch, or tag that clone checks out (default: the commit
//                             elegance-rev pins, the one the prebuilt library has)
// ELEGANCE_CACHE_DIR          where clones go (default: the user cache folder's elegance/)
// ELEGANCE_BUILD_DIR          a static build (default: $ELEGANCE_ROOT/build/dev-release-static if built)
// ELEGANCE_SHARED_BUILD_DIR   a shared build, for `dynamic` (default: $ELEGANCE_ROOT/build/dev-release if built)
// ELEGANCE_AUTO_BUILD=0       fail instead of building Elegance
//
// Without a build tree, this script builds Elegance itself with CMake and vcpkg, into
// $ELEGANCE_ROOT/build/cargo-release-static (or cargo-release); see build_cmake.rs for how it
// finds (or bootstraps) vcpkg, CMake, Ninja, and the compiler. Without a source tree, it clones
// Elegance once into the user cache folder (%LOCALAPPDATA%\elegance\src or ~/.cache/elegance/src),
// where every project that uses these bindings shares it and its build.
//
// The C API passes std::string and std::function across to Elegance, so it must use the same
// compiler and C runtime. Rust links the release CRT (/MD), so use release-CRT builds of
// Elegance, not dev-debug (/MDd).
//
// On Mikros, none of this: apps link the system's library (build_mikros.rs).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

mod build_runtime;
#[path = "build_cmake.rs"]
mod cmake;
#[path = "build_mikros.rs"]
mod mikros;
#[path = "build_prebuilt.rs"]
mod prebuilt;

/// Elegance's C API, in its source tree's c/ folder.
const C_API_FILES: &[&str] = &[
    "core.cpp",
    "views.cpp",
    "ext.cpp",
    "platform.cpp",
    "styles.cpp",
    "embed.cpp",
];

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dynamic = env::var_os("CARGO_FEATURE_DYNAMIC").is_some();
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("mikros") {
        let lines = mikros::link_lines(|name| env::var_os(name).map(|v| v.to_string_lossy().into_owned()), dynamic)
            .unwrap_or_else(|error| panic!("\n\nelegance-sys: {error}\n"));
        for line in lines {
            println!("{line}");
        }
        return;
    }
    // `dynamic` is for previews, whose host comes from a source build.
    if let Some(native) = (!dynamic).then(|| prebuilt::find(&manifest)).flatten() {
        println!(
            "cargo:rerun-if-changed={}",
            native.join("elegance-link.txt").display()
        );
        check_header(&native.join("include/elg-c/elegance.h"), &manifest);
        let link = prebuilt::link_manifest(&native)
            .unwrap_or_else(|error| panic!("\n\nelegance-sys: {error}\n"));
        let runtime = copy_runtime_files(&link.runtime);
        for (kind, library) in &link.libs {
            link_lib(kind, library, &runtime);
        }
        println!("cargo:native_dir={}", native.display());
        println!("cargo:dynamic=false");
        return;
    }

    let root = elegance_root(&manifest);
    let (build_var, preset) = if dynamic {
        ("ELEGANCE_SHARED_BUILD_DIR", "dev-release")
    } else {
        ("ELEGANCE_BUILD_DIR", "dev-release-static")
    };
    println!("cargo:rerun-if-env-changed={build_var}");
    println!("cargo:rerun-if-env-changed=ELEGANCE_AUTO_BUILD");
    let c_api = root.join("c");
    if !c_api.join("shim.h").is_file() {
        panic!(
            "\n\nelegance-sys: {} has no C API (c/shim.h). Use an Elegance checkout at or after the commit \
             elegance-rev pins.\n",
            root.display()
        );
    }
    check_header(&c_api.join("include/elg-c/elegance.h"), &manifest);
    let c_api_files: Vec<PathBuf> = C_API_FILES.iter().map(|file| c_api.join(file)).collect();
    println!("cargo:rerun-if-changed={}", c_api.join("shim.h").display());
    for file in &c_api_files {
        println!("cargo:rerun-if-changed={}", file.display());
    }

    // An explicit build tree, else the preset's if it's built, else one this script builds.
    let build = match env::var_os(build_var).filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None if is_built(&root.join("build").join(preset), dynamic) => {
            root.join("build").join(preset)
        }
        None if env::var("ELEGANCE_AUTO_BUILD").is_ok_and(|v| v == "0") => {
            missing_build(&root.join("build").join(preset), &root, preset, build_var)
        }
        None => {
            let build = root.join("build").join(if dynamic {
                "cargo-release"
            } else {
                "cargo-release-static"
            });
            cmake::build_elegance(&root, &build, dynamic);
            build
        }
    };

    let generated = build.join("src").join("generated");
    if !generated.join("elg").join("export.h").exists() {
        missing_build(&build, &root, preset, build_var);
    }
    let link = if dynamic {
        Link::shared(&build)
    } else {
        Link::from_manifest(&build)
    };
    let link = link.unwrap_or_else(|| missing_build(&build, &root, preset, build_var));

    let mut shim = cc::Build::new();
    shim.cpp(true)
        .files(&c_api_files)
        .include(root.join("include"))
        .include(&generated)
        .define("NOMINMAX", None)
        .static_crt(false)
        .warnings(false);
    for define in &link.defines {
        match define.split_once('=') {
            Some((name, value)) => shim.define(name, value),
            None => shim.define(define, None),
        };
    }
    if shim.get_compiler().is_like_msvc() {
        shim.flag("/std:c++latest")
            .flag("/EHsc")
            .flag("/permissive-")
            .flag("/utf-8")
            .flag("/Zc:__cplusplus");
    } else {
        shim.flag("-std=c++23");
    }
    shim.compile("elegance_shim");

    let runtime = copy_runtime_files(&link.runtime);
    for (kind, lib) in &link.libs {
        link_lib(kind, lib, &runtime);
    }
    println!("cargo:root={}", root.display());
    println!("cargo:build_dir={}", build.display());
    println!("cargo:dynamic={dynamic}");
}

// ELEGANCE_ROOT, else a checkout beside this workspace, else a clone in the user cache folder.
/// Fails the build unless `header` is the C header src/bindings.rs was generated from: a library
/// whose header differs has other functions or structs than those Rust declares.
fn check_header(header: &Path, manifest: &Path) {
    println!("cargo:rerun-if-changed={}", header.display());
    let bytes = fs::read(header).unwrap_or_else(|error| {
        panic!("\n\nelegance-sys: can't read Elegance's C header {}: {error}\n", header.display())
    });
    // 64-bit FNV-1a, as generate.py computes it, of the text without CRs: Windows' packages are
    // built from a checkout that ends its lines with CR LF.
    let hash = bytes
        .iter()
        .filter(|&&byte| byte != b'\r')
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    let bindings = fs::read_to_string(manifest.join("src/bindings.rs")).unwrap();
    let expected = bindings
        .lines()
        .find_map(|line| line.strip_prefix("pub const ELEGANCE_HEADER_HASH: u64 = "))
        .and_then(|value| u64::from_str_radix(value.trim_end_matches(';').trim_start_matches("0x"), 16).ok())
        .expect("src/bindings.rs has no ELEGANCE_HEADER_HASH");
    if hash != expected {
        panic!(
            "\n\nelegance-sys: {} isn't the header src/bindings.rs was generated from: regenerate the bindings \
             with `python3 elegance-sys/generate.py {}`\n",
            header.display(),
            header.display()
        );
    }
}

fn elegance_root(manifest: &Path) -> PathBuf {
    println!("cargo:rerun-if-env-changed=ELEGANCE_ROOT");
    println!("cargo:rerun-if-env-changed=ELEGANCE_GIT_REF");
    if let Some(root) = env::var_os("ELEGANCE_ROOT").filter(|r| !r.is_empty()) {
        return PathBuf::from(root);
    }
    let sibling = manifest.join("..").join("..").join("elegance");
    if sibling.join("CMakeLists.txt").is_file() {
        return sibling;
    }
    let reference = env::var("ELEGANCE_GIT_REF")
        .ok()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| prebuilt::pinned_elegance(manifest));
    cmake::clone_elegance(&reference)
}

fn is_built(build: &Path, dynamic: bool) -> bool {
    let library = if dynamic {
        build_runtime::shared_library(build).is_some()
            && build
                .join("bin")
                .join(format!("elegance-preview{}", env::consts::EXE_SUFFIX))
                .exists()
    } else {
        build.join("elegance-link.txt").exists()
    };
    library && build.join("src/generated/elg/export.h").exists()
}

fn missing_build(build: &Path, root: &Path, preset: &str, build_var: &str) -> ! {
    let target = if preset == "dev-release" {
        "elegance elegance-preview"
    } else {
        "elegance"
    };
    panic!(
        "\n\nelegance-sys: no usable Elegance build at {}.\nBuild Elegance first (from a VS developer prompt, in {}):\n    \
         cmake --preset {preset}\n    cmake --build build/{preset} --target {target}\nor set {build_var} to a \
         built tree that uses the release C runtime (/MD).\nWithout {build_var} or ELEGANCE_AUTO_BUILD=0, \
         elegance-sys builds Elegance itself.\n",
        build.display(),
        root.display()
    );
}

#[derive(Default)]
struct Link {
    /// (kind, name or file): "static" or "lib".
    libs: Vec<(&'static str, String)>,
    defines: Vec<String>,
    /// Shared libraries and preview hosts, or folders containing them, to copy beside the binaries.
    runtime: Vec<PathBuf>,
}

impl Link {
    // A shared build: the import library on Windows, the shared library elsewhere.
    // Its bin folder also holds the preview host.
    fn shared(build: &Path) -> Option<Link> {
        let file = build_runtime::shared_library(build)?;
        let mut runtime = vec![build.join("bin")];
        if file.extension().is_some_and(|ext| ext != "lib")
            && file.parent() != Some(build.join("bin").as_path())
        {
            runtime.push(file.clone());
        }
        Some(Link {
            libs: vec![("lib", file.display().to_string())],
            defines: Vec::new(),
            runtime,
        })
    }

    // A static build: elegance-link.txt, written by Elegance's CMake (cmake/ElgLinkManifest.cmake).
    fn from_manifest(build: &Path) -> Option<Link> {
        let file = build.join("elegance-link.txt");
        println!("cargo:rerun-if-changed={}", file.display());
        let text = fs::read_to_string(&file).ok()?;
        let mut link = Link::default();
        for line in text.lines() {
            let Some((kind, value)) = line.trim().split_once(' ') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match kind {
                "static" if is_rust_staticlib(value) => panic!(
                    "\n\nelegance-sys: {} links AccessKit's static library, a Rust staticlib whose own Rust \
                     standard library clashes with the app's.\nReconfigure it with -DELG_ACCESSKIT_SHARED=ON (the \
                     dev-release-static preset sets it).\n",
                    build.display()
                ),
                "static" => link.libs.push(("static", value.to_owned())),
                // A CMake target the manifest couldn't resolve to a file (Boost::context), which
                // rustc would read as a renamed library. What it stands for is linked elsewhere,
                // or isn't used.
                "lib" if value.contains("::") => println!(
                    "cargo:warning=elegance-sys: skipping `{value}` in {}: a CMake target, not a library",
                    file.display()
                ),
                "lib" => link.libs.push(("lib", value.to_owned())),
                "runtime" | "runtime-dir" => link.runtime.push(PathBuf::from(value)),
                "define" => link.defines.push(value.to_owned()),
                _ => {}
            }
        }
        Some(link)
    }
}

fn is_rust_staticlib(file: &str) -> bool {
    Path::new(file).file_stem().is_some_and(|stem| {
        let stem = stem.to_string_lossy();
        stem == "accesskit" || stem == "libaccesskit"
    })
}

// On macOS, the staged copy of a dylib (see copy_runtime_files), so its loader-relative install
// name reaches every consumer; otherwise `lib` itself.
fn staged_or(lib: &Path, runtime: &[PathBuf]) -> String {
    let staged = (env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos"))
        .then_some(lib)
        .filter(|path| path.extension().is_some_and(|ext| ext == "dylib"))
        .and_then(|path| {
            runtime
                .iter()
                .find(|file| file.file_name() == path.file_name())
        });
    staged
        .map_or(lib, PathBuf::as_path)
        .to_str()
        .expect("library path must be UTF-8")
        .to_owned()
}

// A library file becomes a search folder and a name; a bare name is a system library.
fn link_lib(kind: &str, lib: &str, runtime: &[PathBuf]) {
    let original = Path::new(lib);
    let staged = staged_or(original, runtime);
    let lib = staged.as_str();
    let path = Path::new(lib);
    let framework = lib
        .strip_prefix("-framework ")
        .or_else(|| lib.strip_prefix("-Wl,-framework,"))
        .or_else(|| lib.strip_prefix("LINKER:-framework,"))
        .map(str::trim)
        .or_else(|| {
            (path.extension().is_some_and(|ext| ext == "framework"))
                .then(|| path.file_stem().and_then(|name| name.to_str()))
                .flatten()
        });
    if let Some(framework) = framework {
        println!("cargo:rustc-link-lib=framework={framework}");
        if path.is_absolute() {
            println!(
                "cargo:rustc-link-search=framework={}",
                path.parent().unwrap().display()
            );
        }
        return;
    }
    let name = if path.is_absolute() {
        // Watch the source, not the staged dylib rewritten by this build script.
        println!("cargo:rerun-if-changed={}", original.display());
        println!(
            "cargo:rustc-link-search=native={}",
            path.parent().unwrap().display()
        );
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        // libfoo.a / libfoo.so link as `foo`; on Windows the file name is the name.
        match (cfg!(windows), stem.strip_prefix("lib")) {
            (false, Some(rest)) => rest.to_owned(),
            _ => stem,
        }
    } else {
        lib.trim_start_matches("-l")
            .trim_end_matches(".lib")
            .to_owned()
    };
    // A static library given as a plain file (`lib /path/libfoo.a`) links statically too.
    let is_archive = path.is_absolute() && path.extension().is_some_and(|ext| ext == "a");
    if kind == "static" || is_archive {
        // Linked into the final binary, not copied into this crate's rlib (it's large).
        println!("cargo:rustc-link-lib=static:-bundle={name}");
    } else {
        println!("cargo:rustc-link-lib=dylib={name}");
    }
}

// Copy runtime libraries and the preview host to where Cargo puts binaries, tests, and examples.
fn copy_runtime_files(runtime: &[PathBuf]) -> Vec<PathBuf> {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    // OUT_DIR is target/<profile>/build/<crate>-<hash>/out, or with Cargo's newer build-dir layout
    // target/<profile>/build/<crate>/<hash>/out: the profile folder is the one holding build/.
    let Some(profile_dir) = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
    else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for item in runtime {
        if item.is_dir() {
            let Ok(entries) = fs::read_dir(item) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path.file_name().unwrap().to_string_lossy();
                if path.is_file() && build_runtime::is_runtime_file(&name) {
                    files.push(path);
                }
            }
        } else if item.is_file() {
            files.push(item.clone());
        }
    }
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let files = if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_runtime::prepare_macos_runtime(&files, &out_dir)
    } else {
        files
    };
    for path in &files {
        for dir in [
            profile_dir.to_path_buf(),
            profile_dir.join("deps"),
            profile_dir.join("examples"),
        ] {
            let _ = fs::create_dir_all(&dir);
            fs::copy(path, dir.join(path.file_name().unwrap())).unwrap_or_else(|error| {
                panic!(
                    "failed to copy {} into {}: {error}",
                    path.display(),
                    dir.display()
                )
            });
        }
    }
    files
}
