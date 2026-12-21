//! With the `embed` feature: builds the frontend, compresses it and generates
//! the table of files that src/assets.rs serves.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "embed")]
    embed::run();
}

#[cfg(feature = "embed")]
mod embed {
    use std::{env, fs, io::Write, path::{Path, PathBuf}, process::Command};

    pub fn run() {
        for p in ["src", "public", "index.html", "package.json", "package-lock.json", "vite.config.ts", "tsconfig.json"] {
            if Path::new("web").join(p).exists() {
                println!("cargo:rerun-if-changed=web/{p}");
            }
        }
        let out = PathBuf::from(env::var("OUT_DIR").unwrap());
        let dist = out.join("web");
        if !Path::new("web/node_modules").exists() {
            npm(&["ci", "--no-audit", "--no-fund"]);
        }
        npm(&["run", "build", "--", "--emptyOutDir", "--outDir", dist.to_str().unwrap()]);

        let mut table = String::from("pub static FILES: &[(&str, &str, &[u8])] = &[\n");
        let mut files = Vec::new();
        walk(&dist, &mut files);
        files.sort();
        for (i, file) in files.iter().enumerate() {
            let url = format!("/{}", file.strip_prefix(&dist).unwrap().to_str().unwrap());
            let gz = out.join(format!("asset{i}.gz"));
            let mut enc = flate2::write::GzEncoder::new(fs::File::create(&gz).unwrap(), flate2::Compression::best());
            enc.write_all(&fs::read(file).unwrap()).unwrap();
            enc.finish().unwrap();
            table += &format!("({url:?}, {:?}, include_bytes!({:?})),\n", mime(&url), gz.to_str().unwrap());
        }
        table += "];\n";
        assert!(table.contains("\"/index.html\""), "the frontend build produced no index.html");
        fs::write(out.join("assets.rs"), table).unwrap();
    }

    fn npm(args: &[&str]) {
        let ok = Command::new("npm").args(args).current_dir("web").status().expect("npm is needed to build with the embed feature");
        assert!(ok.success(), "npm {args:?} failed");
    }

    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { walk(&p, files) } else { files.push(p) }
        }
    }

    fn mime(url: &str) -> &'static str {
        match url.rsplit('.').next().unwrap() {
            "html" => "text/html; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "woff2" => "font/woff2",
            "json" => "application/json",
            "webmanifest" => "application/manifest+json",
            _ => "application/octet-stream",
        }
    }
}
