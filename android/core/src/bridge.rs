//! What `Engine.java` calls. A page of results stays here and is read one
//! row at a time, so a search costs the same however many names it found.
use crate::{
    session::{Page, Session, Sink},
    texts::Next,
};
use biteverything::{
    index::{Kind, Settings},
    search::{Query, Sort},
};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JLongArray, JObject, JObjectArray, JString, JValue},
    sys::{jboolean, jint, jlong, jstring},
};
use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::Arc,
};

struct Listener {
    vm: JavaVM,
    engine: GlobalRef,
}

impl Listener {
    // Threads of the session stay attached until they end.
    fn call(&self, with: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<()>) -> bool {
        let Ok(mut env) = self.vm.attach_current_thread_as_daemon() else {
            return false;
        };
        // Strings made for a call are let go with it. These threads never
        // return to Java, which would do that otherwise.
        let done = env.with_local_frame(8, |env| with(env, self.engine.as_obj()));
        if done.is_err() {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        done.is_ok()
    }
}

impl Sink for Listener {
    fn found(&self, id: u64, page: Page) {
        let (seen, results) = (page.texts.len(), &page.files);
        let state = i32::from(results.loose) | i32::from(results.partial) << 1;
        let (total, rows) = (
            (results.total + seen) as jlong,
            (results.hits.len() + seen) as jint,
        );
        let micros = results.elapsed.as_micros() as jlong;
        let note = results.problem.clone().or(results.suggestion.clone());
        let wrong = results.problem.is_some();
        let page = Box::into_raw(Box::new(page));
        let taken = self.call(|env, engine| {
            let note = match note {
                Some(note) => JObject::from(env.new_string(note)?),
                None => JObject::null(),
            };
            env.call_method(
                engine,
                "found",
                "(JJJIJIZLjava/lang/String;)V",
                &[
                    JValue::Long(id as jlong),
                    JValue::Long(page as jlong),
                    JValue::Long(total),
                    JValue::Int(rows),
                    JValue::Long(micros),
                    JValue::Int(state),
                    JValue::Bool(wrong.into()),
                    JValue::Object(&note),
                ],
            )?;
            Ok(())
        });
        if !taken {
            // Java never saw it, so nobody else lets it go.
            drop(unsafe { Box::from_raw(page) });
        }
    }

    fn indexed(&self, count: usize, scanning: bool) {
        self.call(|env, engine| {
            let args = [JValue::Long(count as jlong), JValue::Bool(scanning.into())];
            env.call_method(engine, "indexed", "(JZ)V", &args)?;
            Ok(())
        });
    }
}

fn text(env: &mut JNIEnv, from: &JString) -> String {
    env.get_string(from).map(Into::into).unwrap_or_default()
}

fn settings(env: &mut JNIEnv, roots: &JObjectArray, hidden: jboolean) -> Settings {
    let count = env.get_array_length(roots).unwrap_or(0);
    let roots = (0..count).filter_map(|i| {
        let root = JString::from(env.get_object_array_element(roots, i).ok()?);
        Some(PathBuf::from(text(env, &root)))
    });
    Settings {
        roots: roots.collect(),
        hidden: hidden != 0,
        excluded: vec![],
    }
}

// The session `Engine.java` holds. It is made once and lives as long as the
// app's process does, so the reference is good for every call.
fn session(at: jlong) -> &'static Session {
    unsafe { &*(at as *const Session) }
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_open(
    mut env: JNIEnv,
    engine: JObject,
    folder: JString,
    roots: JObjectArray,
    hidden: jboolean,
) -> jlong {
    let folder = PathBuf::from(text(&mut env, &folder));
    let settings = settings(&mut env, &roots, hidden);
    let (Ok(vm), Ok(engine)) = (env.get_java_vm(), env.new_global_ref(engine)) else {
        return 0;
    };
    let session = Session::new(&folder, settings, Arc::new(Listener { vm, engine }));
    Box::into_raw(Box::new(session)) as jlong
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_start(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) {
    session(at).start();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_pause(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) {
    session(at).pause();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_configure(
    mut env: JNIEnv,
    _: JClass,
    at: jlong,
    roots: JObjectArray,
    hidden: jboolean,
) {
    let settings = settings(&mut env, &roots, hidden);
    session(at).configure(settings);
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_search(
    mut env: JNIEnv,
    _: JClass,
    at: jlong,
    words: JString,
    kind: jint,
    sort: jint,
    limit: jint,
    inside: jboolean,
) -> jlong {
    // The order of the chips and of the sort menu in MainActivity.java.
    let kind = match kind {
        1 => Some(Kind::Folder),
        2 => Some(Kind::Document),
        3 => Some(Kind::Image),
        4 => Some(Kind::Video),
        5 => Some(Kind::Audio),
        6 => Some(Kind::Archive),
        _ => None,
    };
    let (sort, descending) = match sort {
        1 => (Sort::Name, false),
        2 => (Sort::Modified, true),
        3 => (Sort::Size, true),
        _ => (Sort::Best, false),
    };
    let query = Query {
        text: text(&mut env, &words),
        kind,
        sort,
        descending,
        limit: limit.max(1) as usize,
        ..Query::default()
    };
    let session = session(at);
    let id = match inside {
        0 => session.search(query),
        _ => session.search_inside(query),
    };
    id as jlong
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_opened(
    mut env: JNIEnv,
    _: JClass,
    at: jlong,
    path: JString,
) {
    let path = text(&mut env, &path);
    session(at).opened(Path::new(&path));
}

/// The folder and the name of row `row`, parted by a slash, with its size,
/// time and kind in `facts`.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_row(
    env: JNIEnv,
    _: JClass,
    page: jlong,
    row: jint,
    facts: JLongArray,
) -> jstring {
    // A page `found` handed over and `free` has not taken back.
    let page = unsafe { &*(page as *const Page) };
    let row = row.max(0) as usize;
    let (path, told) = if let Some(p) = page.texts.get(row) {
        let told = [p.size as jlong, p.modified, p.kind as jlong];
        (p.path.clone(), told)
    } else if row - page.texts.len() < page.files.hits.len() {
        let (folder, entry) = page.files.row(row - page.texts.len());
        let told = [
            entry.size() as jlong,
            entry.modified(),
            entry.kind() as jlong,
        ];
        (folder.path().join(&*folder.name(entry)), told)
    } else {
        return null_mut();
    };
    let _ = env.set_long_array_region(&facts, 0, &told);
    env.new_string(path.to_string_lossy())
        .map_or(null_mut(), |s| s.into_raw())
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_free(
    _: JNIEnv,
    _: JClass,
    page: jlong,
) {
    // A page `found` handed over, which Java gives back once.
    drop(unsafe { Box::from_raw(page as *mut Page) });
}

/// The path of the next picture to read, nothing at all when every one is
/// read, or an empty path while the index is not ready to say.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_nextPicture(
    env: JNIEnv,
    _: JClass,
    at: jlong,
) -> jstring {
    let path = match session(at).next_picture() {
        Next::Read(picture) => picture.path.to_string_lossy().into_owned(),
        Next::Wait => String::new(),
        Next::Done => return null_mut(),
    };
    env.new_string(path).map_or(null_mut(), |s| s.into_raw())
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_pictured(
    mut env: JNIEnv,
    _: JClass,
    at: jlong,
    path: JString,
    words: JString,
) {
    let (path, words) = (text(&mut env, &path), text(&mut env, &words));
    session(at).pictured(Path::new(&path), &words);
}

/// How many pictures are read, in the upper half, of how many.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_progress(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) -> jlong {
    let (read, all) = session(at).progress();
    (read as jlong) << 32 | all as jlong
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_forgetPictures(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) {
    session(at).forget_pictures();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_leavePicture(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) {
    session(at).leave_picture();
}

/// The same as `progress`, of documents.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_lewisjohnvillamor_biteverything_Engine_documents(
    _: JNIEnv,
    _: JClass,
    at: jlong,
) -> jlong {
    let (read, all) = session(at).documents();
    (read as jlong) << 32 | all as jlong
}
