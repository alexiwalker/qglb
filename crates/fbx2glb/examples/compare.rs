//! Converts FBX files, and measures how far each result is from the original.
//! With `--save <folder>` as the first arguments, also keeps the results there.

#[path = "../tests/common/mod.rs"]
mod common;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut save = None;
    if args.first().is_some_and(|arg| arg == "--save") {
        save = Some(std::path::PathBuf::from(args[1].clone()));
        args.drain(..2);
    }
    // Takes the animations from a second reading of the file, as if it were another one.
    let merged = args.first().is_some_and(|arg| arg == "--merged");
    if merged {
        args.remove(0);
    }
    std::panic::set_hook(Box::new(|_| {}));
    for path in args {
        let path = std::path::Path::new(&path);
        let bytes = std::fs::read(path).expect("the file");
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let result = std::panic::catch_unwind(|| {
            match if merged {
                common::remade(path)
            } else {
                fbx2glb::convert_file(path)
            } {
                Ok(model) => {
                    if let Some(folder) = &save {
                        let out = folder.join(&name).with_extension("glb");
                        model.save(&out).expect("saved");
                    }
                    match common::compare(&bytes, &model) {
                        Some(r) => format!(
                            "{}\t{:.7}\t{}\t{}\t{}\t{}",
                            if r.uneven.is_empty() && r.worst < 1e-4 {
                                "same"
                            } else {
                                "DIFFERS"
                            },
                            r.worst,
                            r.corners,
                            r.place,
                            r.uneven.join("; "),
                            model.warnings.join(" "),
                        ),
                        None => "unreadable the second time".into(),
                    }
                }
                Err(error) => format!("refused\t{error}"),
            }
        });
        match result {
            Ok(text) => println!("{name}\t{text}"),
            Err(error) => {
                let text = error.downcast_ref::<String>().cloned();
                let text = text.or(error.downcast_ref::<&str>().map(|s| s.to_string()));
                println!("{name}\tPANIC\t{}", text.unwrap_or_default());
            }
        }
    }
}
