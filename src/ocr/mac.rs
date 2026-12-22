//! The Vision framework, which macOS has had words in pictures read by since
//! 10.15. It is loaded when first needed, not when the app starts.
use super::{Refused, Until, header::Picture};
use objc2::{
    encode::{Encoding, RefEncode},
    msg_send,
    rc::autoreleasepool,
    runtime::{AnyClass, AnyObject, Sel},
    sel,
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs::File,
    ptr::null_mut,
    sync::mpsc::{RecvTimeoutError, channel},
};

type Id = *mut AnyObject;

unsafe extern "C" {
    // Both take NUL terminated text. What is loaded stays.
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Pixels as the system holds them.
#[repr(C)]
struct CgImage {
    _held: [u8; 0],
}

// SAFETY: how Objective-C names a CGImageRef.
unsafe impl RefEncode for CgImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

const MISSING: Refused =
    Refused::Engine("Reading pictures needs the Vision part of macOS 10.15 or later.");
const DAMAGED: Refused = Refused::Picture("The picture is damaged.");
const UNREAD: Refused = Refused::Picture("The words in the picture could not be read.");
// The longest side given to the engine.
const SIDE: u32 = 10_000;

type Source = unsafe extern "C" fn(data: Id, options: Id) -> *mut c_void;
type Thumbnail = unsafe extern "C" fn(source: *mut c_void, at: usize, options: Id) -> *mut CgImage;
type Release = unsafe extern "C" fn(*mut c_void);

/// The functions of ImageIO that are used, and the names of its options.
struct ImageIo {
    source: Source,
    thumbnail: Thumbnail,
    release: Release,
    always: Id,
    turned: Id,
    longest: Id,
    now: Id,
}

impl ImageIo {
    fn load() -> Option<Self> {
        const NOW: c_int = 2;
        let path = c"/System/Library/Frameworks/ImageIO.framework/ImageIO";
        // SAFETY: the types are those of the headers. The names of options
        // are constants, each a place that holds a string.
        unsafe {
            let library = dlopen(path.as_ptr(), NOW);
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| {
                let found = dlsym(library, name.as_ptr());
                (!found.is_null()).then_some(found)
            };
            let option = |name| {
                let held = *find(name)?.cast::<Id>();
                (!held.is_null()).then_some(held)
            };
            Some(Self {
                source: std::mem::transmute::<*mut c_void, Source>(find(
                    c"CGImageSourceCreateWithData",
                )?),
                thumbnail: std::mem::transmute::<*mut c_void, Thumbnail>(find(
                    c"CGImageSourceCreateThumbnailAtIndex",
                )?),
                release: std::mem::transmute::<*mut c_void, Release>(find(c"CFRelease")?),
                always: option(c"kCGImageSourceCreateThumbnailFromImageAlways")?,
                turned: option(c"kCGImageSourceCreateThumbnailWithTransform")?,
                longest: option(c"kCGImageSourceThumbnailMaxPixelSize")?,
                now: option(c"kCGImageSourceShouldCacheImmediately")?,
            })
        }
    }

    /// Unpacks the picture the right way up, no larger than need be.
    ///
    /// # Safety
    /// Within an autorelease pool.
    unsafe fn unpack(&self, bytes: Vec<u8>, picture: Picture) -> Option<Image<'_>> {
        let (width, height) = super::fit(picture.width, picture.height, SIDE);
        // SAFETY: the bytes are copied, the options outlive the calls, and
        // both objects made are let go once.
        unsafe {
            let data: Id = msg_send![
                class(c"NSData")?,
                dataWithBytes: bytes.as_ptr().cast::<c_void>(),
                length: bytes.len()
            ];
            drop(bytes);
            let options: Id = msg_send![class(c"NSMutableDictionary")?, dictionary];
            if data.is_null() || options.is_null() {
                return None;
            }
            let number = class(c"NSNumber")?;
            let yes: Id = msg_send![number, numberWithBool: true];
            let longest: Id =
                msg_send![number, numberWithUnsignedInteger: width.max(height) as usize];
            for (key, value) in [
                (self.always, yes),
                (self.turned, yes),
                (self.now, yes),
                (self.longest, longest),
            ] {
                let _: () = msg_send![options, setObject: value, forKey: key];
            }
            let source = (self.source)(data, null_mut());
            if source.is_null() {
                return None;
            }
            let image = (self.thumbnail)(source, 0, options);
            (self.release)(source);
            // Made only for a picture there is: letting go of none ends the app.
            if image.is_null() {
                return None;
            }
            Some(Image {
                image,
                release: &self.release,
            })
        }
    }
}

struct Image<'a> {
    image: *mut CgImage,
    release: &'a Release,
}

impl Drop for Image<'_> {
    fn drop(&mut self) {
        // SAFETY: made by the system and let go once.
        unsafe { (self.release)(self.image.cast()) };
    }
}

fn class(name: &CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

/// A new object of a class, let go with the pool.
///
/// # Safety
/// Within an autorelease pool, for a class that can be made with nothing.
unsafe fn new(name: &CStr) -> Option<Id> {
    unsafe {
        let made: Id = msg_send![class(name)?, new];
        if made.is_null() {
            return None;
        }
        Some(msg_send![made, autorelease])
    }
}

/// What is in an NSArray, or nothing where there is none.
///
/// # Safety
/// The array has to be one, or null.
unsafe fn items(array: Id) -> Vec<Id> {
    if array.is_null() {
        return vec![];
    }
    unsafe {
        let count: usize = msg_send![array, count];
        (0..count)
            .map(|i| msg_send![array, objectAtIndex: i])
            .collect()
    }
}

/// Copies the text of an NSString.
///
/// # Safety
/// The string has to be one, or null.
unsafe fn text(string: Id) -> String {
    if string.is_null() {
        return String::new();
    }
    unsafe {
        let text: *const c_char = msg_send![string, UTF8String];
        if text.is_null() {
            return String::new();
        }
        CStr::from_ptr(text).to_string_lossy().into_owned()
    }
}

/// Whether an object has a function some versions of macOS lack.
unsafe fn has(object: Id, name: Sel) -> bool {
    unsafe { msg_send![object, respondsToSelector: name] }
}

/// The languages a request can read, as NSStrings.
///
/// # Safety
/// Within an autorelease pool, for a VNRecognizeTextRequest.
unsafe fn supported(request: Id) -> Vec<Id> {
    unsafe {
        let ask = sel!(supportedRecognitionLanguagesAndReturnError:);
        if has(request, ask) {
            return items(msg_send![
                request,
                supportedRecognitionLanguagesAndReturnError: null_mut::<Id>()
            ]);
        }
        // Before macOS 12.
        const ACCURATE: isize = 0;
        let kind: &AnyClass = msg_send![request, class];
        let revision: usize = msg_send![request, revision];
        items(msg_send![
            kind,
            supportedRecognitionLanguagesForTextRecognitionLevel: ACCURATE,
            revision: revision,
            error: null_mut::<Id>()
        ])
    }
}

pub struct Reader {
    images: ImageIo,
    languages: Vec<String>,
}

impl Reader {
    pub fn new() -> Result<Self, Refused> {
        const NOW: c_int = 2;
        let path = c"/System/Library/Frameworks/Vision.framework/Vision";
        // SAFETY: the path is NUL terminated.
        if unsafe { dlopen(path.as_ptr(), NOW) }.is_null() {
            return Err(MISSING);
        }
        let images = ImageIo::load().ok_or(MISSING)?;
        // SAFETY: the objects are used within the pool.
        let languages = autoreleasepool(|_| unsafe {
            let request = new(c"VNRecognizeTextRequest")?;
            Some(supported(request).into_iter().map(|l| text(l)).collect())
        })
        .ok_or(MISSING)?;
        Ok(Self { images, languages })
    }

    pub fn languages(&self) -> Vec<String> {
        self.languages.clone()
    }

    pub fn read(&mut self, file: File, picture: Picture, until: &Until) -> Result<String, Refused> {
        let bytes = super::bytes(file)?;
        // Everything the system makes on the way goes with the pool, so one
        // picture leaves nothing behind for the next.
        autoreleasepool(|_| {
            // SAFETY: within the pool, which the image does not outlive.
            let image = unsafe { self.images.unpack(bytes, picture) }.ok_or(DAMAGED)?;
            until.check()?;
            // SAFETY: as above.
            unsafe { recognize(&image, until) }
        })
    }
}

/// Reads the words, a line for each run of them the system finds.
///
/// # Safety
/// Within an autorelease pool.
unsafe fn recognize(image: &Image, until: &Until) -> Result<String, Refused> {
    // SAFETY: every message is one its object has, with arguments of the types
    // in the headers, and all of them live until the pool goes.
    unsafe {
        // The careful way of reading is what a request starts with.
        let request = new(c"VNRecognizeTextRequest").ok_or(MISSING)?;
        let languages = wanted(request);
        if !languages.is_null() {
            let _: () = msg_send![request, setRecognitionLanguages: languages];
        }
        // From macOS 13 it can also tell the language by itself.
        if has(request, sel!(setAutomaticallyDetectsLanguage:)) {
            let _: () = msg_send![request, setAutomaticallyDetectsLanguage: true];
        }
        let array = class(c"NSArray").ok_or(MISSING)?;
        let options: Id = msg_send![class(c"NSDictionary").ok_or(MISSING)?, dictionary];
        let requests: Id = msg_send![array, arrayWithObject: request];
        let handler: Id = msg_send![class(c"VNImageRequestHandler").ok_or(MISSING)?, alloc];
        let handler: Id = msg_send![handler, initWithCGImage: image.image, options: options];
        if handler.is_null() {
            return Err(UNREAD);
        }
        let handler: Id = msg_send![handler, autorelease];
        let done = watched(
            request,
            until,
            || msg_send![handler, performRequests: requests, error: null_mut::<Id>()],
        )?;
        if !done {
            return Err(UNREAD);
        }
        let mut lines = String::new();
        for found in items(msg_send![request, results]) {
            let best: Id = msg_send![found, topCandidates: 1_usize];
            for candidate in items(best) {
                lines += &text(msg_send![candidate, string]);
                lines.push('\n');
            }
        }
        Ok(lines)
    }
}

/// The languages to look for first: the person's own that can be read, then
/// English. Nothing where there are none, which leaves the system's choice.
unsafe fn wanted(request: Id) -> Id {
    // SAFETY: as for the caller.
    unsafe {
        let (Some(locale), Some(array)) = (class(c"NSLocale"), class(c"NSMutableArray")) else {
            return null_mut();
        };
        let there: Vec<_> = supported(request)
            .into_iter()
            .map(|l| (text(l), l))
            .collect();
        let preferred: Vec<_> = items(msg_send![locale, preferredLanguages])
            .into_iter()
            .map(|l| text(l))
            .collect();
        let names: Vec<_> = there.iter().map(|(name, _)| name.as_str()).collect();
        let chosen = super::choose(&preferred, &names);
        if chosen.is_empty() {
            return null_mut();
        }
        let list: Id = msg_send![array, array];
        for i in chosen {
            let _: () = msg_send![list, addObject: there[i].1];
        }
        list
    }
}

/// Runs `work`, which only ends by itself or by the request being called off,
/// and calls it off when it is to be given up.
unsafe fn watched(
    request: Id,
    until: &Until,
    work: impl FnOnce() -> bool,
) -> Result<bool, Refused> {
    let address = request as usize;
    let (tx, rx) = channel::<()>();
    std::thread::scope(|scope| {
        let watcher = scope.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(Until::STEP) {
                if let Err(why) = until.check() {
                    // SAFETY: a request may be called off from any thread, and
                    // this one lives until `work` has ended.
                    let _: () = unsafe { msg_send![address as Id, cancel] };
                    return Err(why);
                }
            }
            Ok(())
        });
        let done = work();
        drop(tx);
        // What was read in full is kept, even if that was only just.
        match watcher.join().unwrap_or(Ok(())) {
            Err(why) if !done => Err(why),
            _ => Ok(done),
        }
    })
}
