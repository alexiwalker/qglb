//! `fbx2glb model.fbx [model.glb | model.gltf] [--add animations.fbx[:clip,...]]`

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

use fbx2glb::{Error, Format, Model, Pick, Source, convert_file, merge};

const HELP: &str = "\
Converts FBX files to glTF.

Usage: fbx2glb [options] <file.fbx> [<file.glb> | <file.gltf>]
       fbx2glb [options] <file.fbx>...
       fbx2glb [options] <model.fbx> --add <animations.fbx>[:<clip>,...] [<output>]
       fbx2glb --list <file.fbx>...

The name to save under decides the format: one binary file (.glb), or one text file with
the data inside it (.gltf). Without a name, model.fbx becomes model.glb next to it.

Animations from other files can be added to a model. After a colon, pick some of them by
their name or number, and give new names with an equals sign:

  fbx2glb hero.fbx --add Run.fbx --add pack.fbx:wave,3=Jump -o hero.glb

Options:
  -a, --add <file>     Add animations from another file. May be given many times
  -c, --clips <list>   Which of the model's own animations to keep, or none
  -l, --list           List the animations in files, and convert nothing
  -o, --output <file>  The name to save under
      --gltf           Make .gltf files where no name is given
  -f, --force          Replace files that exist
  -q, --quiet          Only report errors
  -h, --help           Show this
  -V, --version        Show the version";

struct Args {
    inputs: Vec<PathBuf>,
    output: Option<PathBuf>,
    adds: Vec<OsString>,
    clips: Option<String>,
    list: bool,
    gltf: bool,
    force: bool,
    quiet: bool,
}

fn parse() -> Result<Args, String> {
    let mut args = Args {
        inputs: Vec::new(),
        output: None,
        adds: Vec::new(),
        clips: None,
        list: false,
        gltf: false,
        force: false,
        quiet: false,
    };
    let mut only_files = false;
    let mut given = std::env::args_os().skip(1);
    while let Some(arg) = given.next() {
        match arg.to_str().filter(|_| !only_files) {
            Some("--") => only_files = true,
            Some("-h" | "--help") => {
                println!("{HELP}");
                std::process::exit(0);
            }
            Some("-V" | "--version") => {
                println!("fbx2glb {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            Some("-f" | "--force") => args.force = true,
            Some("-q" | "--quiet") => args.quiet = true,
            Some("--gltf") => args.gltf = true,
            Some("-l" | "--list") => args.list = true,
            Some("-a" | "--add") => {
                args.adds
                    .push(given.next().ok_or("--add needs a file name")?);
            }
            Some("-c" | "--clips") => {
                let list = given.next().ok_or("--clips needs names, or none")?;
                args.clips = Some(list.to_string_lossy().into_owned());
            }
            Some("-o" | "--output") => {
                let name = given.next().ok_or("--output needs a file name")?;
                args.output = Some(name.into());
            }
            Some(other) if other.len() > 1 && other.starts_with('-') => {
                return Err(format!("there is no option {other}"));
            }
            _ => args.inputs.push(arg.into()),
        }
    }
    if args.output.is_none() && args.inputs.len() > 1 && !args.list {
        args.output = args.inputs.pop_if(|last| Format::of(last).is_some());
    }
    if let Some(input) = args.inputs.iter().find(|file| Format::of(file).is_some()) {
        return Err(format!("{} is glTF already", input.display()));
    }
    if let Some(output) = &args.output {
        if args.inputs.len() > 1 {
            return Err("several files can't be saved under one name".into());
        }
        if Format::of(output).is_none() {
            return Err(Error::Format(output.clone()).to_string());
        }
    }
    if args.inputs.is_empty() {
        return Err("no FBX file given".into());
    }
    if (!args.adds.is_empty() || args.clips.is_some()) && args.inputs.len() > 1 {
        return Err("animations can only be picked for one model at a time".into());
    }
    Ok(args)
}

fn describe(model: &Model) -> String {
    let s = model.summary();
    let some = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {many}")),
    };
    [
        some(s.triangles, "triangle", "triangles"),
        some(s.joints, "bone", "bones"),
        some(s.materials, "material", "materials"),
        some(s.images, "texture", "textures"),
        some(s.animations, "animation", "animations"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// Splits `pack.fbx:wave,3=Jump` into the file and what to pick from it.
fn split(add: &OsString) -> (PathBuf, Option<String>) {
    let whole = PathBuf::from(add);
    let text = add.to_string_lossy();
    if whole.is_file() {
        return (whole, None);
    }
    match text.to_lowercase().rfind(".fbx:") {
        Some(at) if text.is_char_boundary(at + 5) => {
            (text[..at + 4].into(), Some(text[at + 5..].to_string()))
        }
        _ => (whole, None),
    }
}

/// The clips that a list asks for, with what to call them. All that move, without a list.
fn pick(source: &Source, list: Option<&str>) -> Result<Vec<(usize, String)>, String> {
    let clips = source.clips();
    let Some(list) = list else {
        let moving = clips.iter().enumerate().filter(|(_, clip)| clip.moves);
        return Ok(moving.map(|(i, clip)| (i, clip.title.clone())).collect());
    };
    if list == "none" {
        return Ok(Vec::new());
    }
    let mut picks = Vec::new();
    for part in list
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let find = |name: &str| {
            let same = |other: &str| other.eq_ignore_ascii_case(name);
            clips
                .iter()
                .position(|clip| same(&clip.title))
                .or_else(|| clips.iter().position(|clip| same(&clip.name)))
                .or_else(|| {
                    let number = name.parse::<usize>().ok()?.checked_sub(1)?;
                    (number < clips.len()).then_some(number)
                })
        };
        // The name in the file may have an equals sign itself.
        let (index, name) = match (find(part), part.rsplit_once('=')) {
            (Some(index), _) => (Some(index), None),
            (None, Some((clip, name))) => (find(clip.trim()), Some(name.trim())),
            (None, None) => (None, None),
        };
        let index = index.ok_or_else(|| {
            let titles: Vec<&str> = clips.iter().map(|clip| &*clip.title).collect();
            let titles = titles.join(", ");
            format!(
                "{}.fbx has no animation {part}. It has: {titles}",
                source.name
            )
        })?;
        let name = name.unwrap_or(&clips[index].title).to_string();
        picks.push((index, name));
    }
    Ok(picks)
}

fn convert(input: &Path, args: &Args) -> Result<Model, String> {
    let told = |path: &Path, error: Error| match error {
        Error::Read(..) => error.to_string(),
        _ => format!("{}: {error}", path.display()),
    };
    if args.adds.is_empty() && args.clips.is_none() {
        return convert_file(input).map_err(|error| told(input, error));
    }
    let open = |path: &Path| Source::open(path).map_err(|error| told(path, error));
    let model = open(input)?;
    let mut others = Vec::new();
    for add in &args.adds {
        let (path, list) = split(add);
        others.push((open(&path)?, list));
    }
    let all = std::iter::once((&model, args.clips.as_deref()));
    let all = all.chain(
        others
            .iter()
            .map(|(source, list)| (source, list.as_deref())),
    );
    let mut picks = Vec::new();
    for (i, (source, list)) in all.enumerate() {
        let picked = pick(source, list)?;
        if picked.is_empty() && i > 0 {
            return Err(format!(
                "{}.fbx has no animation in which anything moves",
                source.name
            ));
        }
        picks.extend(
            picked
                .into_iter()
                .map(|(clip, name)| Pick { source, clip, name }),
        );
    }
    merge(&model, &picks).map_err(|error| told(input, error))
}

fn list(input: &Path) -> Result<(), String> {
    let source = Source::open(input).map_err(|error| error.to_string())?;
    let model = if source.has_model() {
        "model"
    } else {
        "no model"
    };
    println!("{} ({model})", input.display());
    for (i, clip) in source.clips().iter().enumerate() {
        let still = if clip.moves { "" } else { "  (nothing moves)" };
        let title = &clip.title;
        println!("  {:>3}  {title:<28} {:>7.2} s{still}", i + 1, clip.seconds);
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("fbx2glb: {error}. Try fbx2glb --help.");
            return ExitCode::from(2);
        }
    };
    if args.list {
        let mut code = ExitCode::SUCCESS;
        for input in &args.inputs {
            if let Err(error) = list(input) {
                eprintln!("{error}");
                code = ExitCode::FAILURE;
            }
        }
        return code;
    }
    let mut failed = false;
    for input in &args.inputs {
        let output = args
            .output
            .clone()
            .unwrap_or_else(|| input.with_extension(if args.gltf { "gltf" } else { "glb" }));
        if output.exists() && !args.force {
            eprintln!(
                "{} exists. Use --force to replace it, or give another name.",
                output.display()
            );
            failed = true;
            continue;
        }
        let result = convert(input, &args).and_then(|model| {
            model.save(&output).map_err(|error| error.to_string())?;
            Ok(model)
        });
        match result {
            Ok(model) => {
                if !args.quiet {
                    println!("{}: {}", output.display(), describe(&model));
                    for warning in &model.warnings {
                        eprintln!("  Note: {warning}");
                    }
                }
            }
            Err(error) => {
                eprintln!("{error}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
