//! fbx2glb for the browser. `site/convert.js` is the other side of this.
//!
//! Everything goes in and out as bytes: the caller asks for room with [`fbx_room`], fills it, and
//! hands it over by calling something. The answer is JSON, at [`fbx_answer`], and what was made
//! is at [`fbx_made`].

#[cfg(target_arch = "wasm32")]
mod libc;

use std::cell::RefCell;

use fbx2glb::{Format, Pick, Source, merge};
use serde_json::{Value, json};

#[derive(Default)]
struct State {
    /// Whatever the caller put in, in the order that it asked for room.
    given: Vec<Vec<u8>>,
    /// The open files, by their numbers.
    sources: Vec<Option<Source>>,
    answer: Vec<u8>,
    made: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Makes room for something to hand over with the next call.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_room(size: usize) -> *mut u8 {
    STATE.with_borrow_mut(|state| {
        state.given.push(vec![0; size]);
        state
            .given
            .last_mut()
            .map_or(std::ptr::null_mut(), |room| room.as_mut_ptr())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn fbx_answer() -> *const u8 {
    STATE.with_borrow(|state| state.answer.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn fbx_answer_size() -> usize {
    STATE.with_borrow(|state| state.answer.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn fbx_made() -> *const u8 {
    STATE.with_borrow(|state| state.made.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn fbx_made_size() -> usize {
    STATE.with_borrow(|state| state.made.len())
}

/// Forgets what was made, which can be large.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_clear() {
    STATE.with_borrow_mut(|state| state.made = Vec::new());
}

fn respond(work: impl FnOnce(&mut State, Vec<Vec<u8>>) -> Result<Value, String>) {
    STATE.with_borrow_mut(|state| {
        let given = std::mem::take(&mut state.given);
        let answer = work(state, given).unwrap_or_else(|error| json!({ "error": error }));
        state.answer = answer.to_string().into_bytes();
    });
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl State {
    fn source(&self, number: usize) -> Result<&Source, String> {
        let source = self.sources.get(number).and_then(Option::as_ref);
        source.ok_or_else(|| "the file is closed".into())
    }
}

/// Opens an FBX file. Given are its name, without the ending, and its contents.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_open() {
    respond(|state, given| {
        let [name, bytes] = &given[..] else {
            return Err("open needs a name and a file".into());
        };
        let source = Source::read(&text(name), bytes).map_err(|error| error.to_string())?;
        let clips: Vec<Value> = source
            .clips()
            .iter()
            .map(|clip| {
                json!({
                    "name": clip.name,
                    "title": clip.title,
                    "seconds": clip.seconds,
                    "moves": clip.moves,
                })
            })
            .collect();
        let model = source.has_model();
        state.sources.push(Some(source));
        Ok(json!({ "source": state.sources.len() - 1, "model": model, "clips": clips }))
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn fbx_close(source: usize) {
    STATE.with_borrow_mut(|state| {
        if let Some(source) = state.sources.get_mut(source) {
            *source = None;
        }
    });
}

/// Hands over a texture that a file refers to. Given are its name and contents.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_add_file(source: usize) {
    respond(|state, mut given| {
        let (Some(bytes), Some(name)) = (given.pop(), given.pop()) else {
            return Err("add_file needs a name and a file".into());
        };
        let source = state.sources.get_mut(source).and_then(Option::as_mut);
        let source = source.ok_or("the file is closed")?;
        source.add_file(&text(&name), bytes);
        Ok(json!({}))
    });
}

/// How well each clip of a file goes with a model.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_fit(source: usize, model: usize) {
    respond(|state, _| {
        let (source, model) = (state.source(source)?, state.source(model)?);
        let fits: Vec<Value> = (0..source.clips().len())
            .map(|clip| {
                let fit = source.fit(clip, model);
                json!({
                    "matched": fit.matched,
                    "total": fit.total,
                    "sameBuild": fit.same_build,
                })
            })
            .collect();
        Ok(fits.into())
    });
}

/// Converts. Given is `{ model, picks: [{ source, clip, name }], text }` as JSON, where
/// `text` asks for `.gltf`.
#[unsafe(no_mangle)]
pub extern "C" fn fbx_convert() {
    respond(|state, given| {
        let wish = given
            .first()
            .and_then(|json| serde_json::from_slice::<Value>(json).ok());
        let wish = wish.ok_or("convert needs to know what")?;
        let number = |value: &Value| value.as_u64().map_or(usize::MAX, |n| n as usize);
        let picks = wish["picks"].as_array().map_or(&[][..], Vec::as_slice);
        let picks = picks
            .iter()
            .map(|pick| {
                Ok(Pick {
                    source: state.source(number(&pick["source"]))?,
                    clip: number(&pick["clip"]),
                    name: pick["name"].as_str().unwrap_or_default().to_string(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let model = merge(state.source(number(&wish["model"]))?, &picks);
        let model = model.map_err(|error| error.to_string())?;
        let format = if wish["text"] == true {
            Format::Gltf
        } else {
            Format::Glb
        };
        let bytes = model.to_bytes(format).map_err(|error| error.to_string())?;
        let s = model.summary();
        let answer = json!({
            "warnings": model.warnings,
            "missing": model.missing,
            "triangles": s.triangles,
            "joints": s.joints,
            "materials": s.materials,
            "images": s.images,
            "animations": s.animations,
        });
        state.made = bytes;
        Ok(answer)
    });
}
