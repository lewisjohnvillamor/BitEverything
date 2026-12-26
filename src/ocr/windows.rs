//! Windows.Media.Ocr, which Windows 10 and 11 come with, called through the
//! tables of functions its objects start with. Works the same from the Store
//! package and from an app that is not packaged.
use super::{Refused, Until, header::Picture};
use std::{
    ffi::c_void,
    mem::{MaybeUninit, transmute_copy},
    ptr::{NonNull, null_mut},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
use windows_sys::core::{GUID, HRESULT};

pub(crate) type This = *mut c_void;

#[link(name = "combase.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn RoInitialize(kind: i32) -> HRESULT;
    fn RoUninitialize();
    fn RoActivateInstance(class: This, out: *mut This) -> HRESULT;
    fn RoGetActivationFactory(class: This, id: *const GUID, out: *mut This) -> HRESULT;
    fn WindowsCreateString(text: *const u16, length: u32, out: *mut This) -> HRESULT;
    fn WindowsDeleteString(text: This) -> HRESULT;
    fn WindowsGetStringRawBuffer(text: This, length: *mut u32) -> *const u16;
}
#[link(name = "shcore.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn CreateRandomAccessStreamOverStream(
        stream: This,
        options: i32,
        id: *const GUID,
        out: *mut This,
    ) -> HRESULT;
}
#[link(name = "shlwapi.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    // Copies the bytes.
    fn SHCreateMemStream(bytes: *const u8, length: u32) -> This;
}

// From Microsoft's metadata, as the windows crate 0.61 has it.
const UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const AGILE: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const ASYNC_INFO: GUID = GUID::from_u128(0x00000036_0000_0000_c000_000000000046);
const RANDOM_ACCESS_STREAM: GUID = GUID::from_u128(0x905a0fe1_bc53_11df_8c49_001e4fc686da);
const ENGINE_STATICS: GUID = GUID::from_u128(0x5bffa85a_3384_3540_9940_699120d428a8);
const DECODER_STATICS: GUID = GUID::from_u128(0x438ccb26_bcef_4e95_bad6_23a822e58d01);
const FRAME: GUID = GUID::from_u128(0x72a49a1c_8081_438d_91bc_94ecfc8185c6);
const FRAME_TO_BITMAP: GUID = GUID::from_u128(0xfe287c9a_420c_4963_87ad_691436e08383);
const TRANSFORM: GUID = GUID::from_u128(0xae755344_e268_4d35_adcf_e995d31a8d34);
// AsyncOperationCompletedHandler of BitmapDecoder, SoftwareBitmap and
// OcrResult, worked out from their names as WinRT does.
const DECODER_DONE: GUID = GUID::from_u128(0xbb6514f2_3cfb_566f_82bc_60aabd302d53);
const BITMAP_DONE: GUID = GUID::from_u128(0xb699b653_33ed_5e2d_a75f_02bf90e32619);
const RESULT_DONE: GUID = GUID::from_u128(0x989c1371_444a_5e7e_b197_9eaaf9d2829a);

// Where each function is in the table of its interface. Three of IUnknown and
// three of IInspectable come first.
mod at {
    pub const QUERY: usize = 0;
    pub const RELEASE: usize = 2;
    // IOcrEngineStatics
    pub const MAX_IMAGE_DIMENSION: usize = 6;
    pub const AVAILABLE_LANGUAGES: usize = 7;
    pub const CREATE_FROM_LANGUAGE: usize = 9;
    pub const CREATE_FROM_PROFILE: usize = 10;
    // IOcrEngine
    pub const RECOGNIZE: usize = 6;
    // IOcrResult and IOcrLine
    pub const LINES: usize = 6;
    pub const LINE_TEXT: usize = 7;
    // ILanguage
    pub const LANGUAGE_TAG: usize = 6;
    // IVectorView
    pub const GET_AT: usize = 6;
    pub const SIZE: usize = 7;
    // IAsyncOperation
    pub const SET_COMPLETED: usize = 6;
    pub const GET_RESULTS: usize = 8;
    // IAsyncInfo
    pub const STATUS: usize = 7;
    pub const CANCEL: usize = 9;
    // IBitmapDecoderStatics
    pub const CREATE_DECODER: usize = 14;
    // IBitmapFrame
    pub const PIXEL_WIDTH: usize = 12;
    pub const PIXEL_HEIGHT: usize = 13;
    // IBitmapFrameWithSoftwareBitmap
    pub const TRANSFORMED: usize = 8;
    // IBitmapTransform
    pub const SET_SCALED_WIDTH: usize = 7;
    pub const SET_SCALED_HEIGHT: usize = 9;
    pub const SET_INTERPOLATION: usize = 11;
}

// Too little memory, as COM says it and as Windows does: none left, or none
// left of what the process may have.
const NO_MEMORY: HRESULT = 0x8007_000e_u32 as i32;
const NOT_ENOUGH_MEMORY: HRESULT = 0x8007_0008_u32 as i32;
const OVER_LIMIT: HRESULT = 0x8007_05af_u32 as i32;
const FAILED: HRESULT = 0x8000_4005_u32 as i32;
const NO_INTERFACE: HRESULT = 0x8000_4002_u32 as i32;
// Another part of the app has set this thread up in its own way, which does.
const CHANGED_MODE: HRESULT = 0x8001_0106_u32 as i32;
// No reader for this kind of picture, such as HEIC without its extension.
const NO_CODEC: HRESULT = 0x8898_2f50_u32 as i32;

const MISSING: Refused =
    Refused::Engine("Reading pictures needs the text recognition of Windows, which is missing.");
const STUCK: Refused = Refused::Engine("The text recognition of Windows stopped answering.");
const UNDECODED: Refused = Refused::Picture("The picture is damaged.");
const UNREAD: Refused = Refused::Picture("The words in the picture could not be read.");

fn ok(result: HRESULT) -> Result<(), HRESULT> {
    if result < 0 { Err(result) } else { Ok(()) }
}

/// An object of the system, let go when dropped.
pub(crate) struct Object(NonNull<c_void>);

impl Object {
    /// Takes over what `make` put in the place it was given.
    pub(crate) fn made(make: impl FnOnce(*mut This) -> HRESULT) -> Result<Self, HRESULT> {
        let mut out = null_mut();
        ok(make(&mut out))?;
        NonNull::new(out).map(Self).ok_or(FAILED)
    }

    /// The object itself, to hand to the system.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) fn raw(&self) -> This {
        self.0.as_ptr()
    }

    /// The function at `n` of the object's table.
    ///
    /// # Safety
    /// `F` has to be the type of that function.
    pub(crate) unsafe fn slot<F: Copy>(&self, n: usize) -> F {
        // SAFETY: a live object starts with a pointer to its table, and the
        // caller says what is at `n`.
        unsafe {
            let table = *self.0.as_ptr().cast::<*const usize>();
            transmute_copy(&*table.add(n))
        }
    }

    fn query(&self, id: &GUID) -> Result<Self, HRESULT> {
        type Query = unsafe extern "system" fn(This, *const GUID, *mut This) -> HRESULT;
        Self::made(|out| unsafe { self.slot::<Query>(at::QUERY)(self.0.as_ptr(), id, out) })
    }

    /// Calls a function that only gives an object back.
    ///
    /// # Safety
    /// There has to be such a function at `n`.
    pub(crate) unsafe fn object(&self, n: usize) -> Result<Self, HRESULT> {
        type Get = unsafe extern "system" fn(This, *mut This) -> HRESULT;
        Self::made(|out| unsafe { self.slot::<Get>(n)(self.0.as_ptr(), out) })
    }

    /// Calls a function that takes an object and gives one back.
    ///
    /// # Safety
    /// There has to be such a function at `n`, for an object like `given`.
    unsafe fn object_from(&self, n: usize, given: &Self) -> Result<Self, HRESULT> {
        type With = unsafe extern "system" fn(This, This, *mut This) -> HRESULT;
        Self::made(|out| unsafe { self.slot::<With>(n)(self.0.as_ptr(), given.0.as_ptr(), out) })
    }

    /// Calls a function that only gives a number back.
    ///
    /// # Safety
    /// There has to be such a function at `n`, of 32 bits.
    unsafe fn number(&self, n: usize) -> Result<u32, HRESULT> {
        type Get = unsafe extern "system" fn(This, *mut u32) -> HRESULT;
        let mut out = MaybeUninit::zeroed();
        unsafe {
            ok(self.slot::<Get>(n)(self.0.as_ptr(), out.as_mut_ptr()))?;
            Ok(out.assume_init())
        }
    }

    /// Calls a function that only takes a number.
    ///
    /// # Safety
    /// There has to be such a function at `n`, of 32 bits.
    unsafe fn set(&self, n: usize, value: u32) -> Result<(), HRESULT> {
        type Set = unsafe extern "system" fn(This, u32) -> HRESULT;
        ok(unsafe { self.slot::<Set>(n)(self.0.as_ptr(), value) })
    }

    /// Calls a function that only gives text back.
    ///
    /// # Safety
    /// There has to be such a function at `n`.
    unsafe fn text(&self, n: usize) -> Result<String, HRESULT> {
        type Get = unsafe extern "system" fn(This, *mut This) -> HRESULT;
        let mut out = Text(null_mut());
        ok(unsafe { self.slot::<Get>(n)(self.0.as_ptr(), &mut out.0) })?;
        Ok(out.read())
    }

    /// Everything in an IVectorView of objects.
    ///
    /// # Safety
    /// The object has to be one.
    unsafe fn items(&self) -> Result<Vec<Self>, HRESULT> {
        type GetAt = unsafe extern "system" fn(This, u32, *mut This) -> HRESULT;
        unsafe {
            (0..self.number(at::SIZE)?)
                .map(|i| Self::made(|out| self.slot::<GetAt>(at::GET_AT)(self.0.as_ptr(), i, out)))
                .collect()
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        type Release = unsafe extern "system" fn(This) -> u32;
        // SAFETY: every object has this function there, and this one's count
        // is held until now.
        unsafe { self.slot::<Release>(at::RELEASE)(self.0.as_ptr()) };
    }
}

/// Text as WinRT holds it. None at all is the empty text.
struct Text(This);

impl Text {
    fn new(text: &str) -> Result<Self, HRESULT> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut out = Self(null_mut());
        // SAFETY: the text is copied.
        ok(unsafe { WindowsCreateString(wide.as_ptr(), wide.len() as u32, &mut out.0) })?;
        Ok(out)
    }

    fn read(&self) -> String {
        let mut length = 0;
        // SAFETY: the units belong to the text, which outlives their copying.
        unsafe {
            let units = WindowsGetStringRawBuffer(self.0, &mut length);
            if units.is_null() {
                return String::new();
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(units, length as usize))
        }
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        // SAFETY: made by the system and let go once.
        unsafe { WindowsDeleteString(self.0) };
    }
}

fn factory(class: &str, id: &GUID) -> Result<Object, HRESULT> {
    let class = Text::new(class)?;
    // SAFETY: the name and the identifier live through the call.
    Object::made(|out| unsafe { RoGetActivationFactory(class.0, id, out) })
}

/// Opened by the system once an operation has ended.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Gate {
    /// Waits at most this long, and says whether the operation has ended.
    fn wait(&self, long: Duration) -> bool {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        *self
            .opened
            .wait_timeout_while(open, long, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }
}

/// What the system calls at the end of an operation, from a thread of its
/// own. It holds on to this for as long as it likes, even once nobody waits.
#[repr(C)]
struct Handler {
    table: *const HandlerTable,
    count: AtomicU32,
    id: GUID,
    gate: Arc<Gate>,
}

#[repr(C)]
struct HandlerTable {
    query: unsafe extern "system" fn(This, *const GUID, *mut This) -> HRESULT,
    add: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
    invoke: unsafe extern "system" fn(This, This, i32) -> HRESULT,
}

static HANDLER: HandlerTable = HandlerTable {
    query: Handler::query,
    add: Handler::add,
    release: Handler::release,
    invoke: Handler::invoke,
};

impl Handler {
    fn object(id: GUID, gate: Arc<Gate>) -> Object {
        let handler = Box::new(Self {
            table: &HANDLER,
            count: AtomicU32::new(1),
            id,
            gate,
        });
        Object(NonNull::from(Box::leak(handler)).cast())
    }

    // SAFETY, for all four: the system passes the handler it was given, which
    // lives until its count is nothing, and pointers good for the call.
    unsafe extern "system" fn query(this: This, id: *const GUID, out: *mut This) -> HRESULT {
        unsafe {
            let same = |g: &GUID| {
                let id = &*id;
                (g.data1, g.data2, g.data3, g.data4) == (id.data1, id.data2, id.data3, id.data4)
            };
            // Agile, as any thread may call it.
            if [UNKNOWN, AGILE, (*this.cast::<Self>()).id].iter().any(same) {
                Self::add(this);
                *out = this;
                0
            } else {
                *out = null_mut();
                NO_INTERFACE
            }
        }
    }
    unsafe extern "system" fn add(this: This) -> u32 {
        unsafe { (*this.cast::<Self>()).count.fetch_add(1, SeqCst) + 1 }
    }
    unsafe extern "system" fn release(this: This) -> u32 {
        unsafe {
            let left = (*this.cast::<Self>()).count.fetch_sub(1, SeqCst) - 1;
            if left == 0 {
                drop(Box::from_raw(this.cast::<Self>()));
            }
            left
        }
    }
    unsafe extern "system" fn invoke(this: This, _: This, _: i32) -> HRESULT {
        let gate = unsafe { &(*this.cast::<Self>()).gate };
        *gate.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        gate.opened.notify_all();
        0
    }
}

/// Why a step gave nothing: an answer of the system's, or it was given up.
enum Fault {
    System(HRESULT),
    Given(Refused),
}

impl From<HRESULT> for Fault {
    fn from(result: HRESULT) -> Self {
        Self::System(result)
    }
}

impl Fault {
    fn or(self, why: Refused) -> Refused {
        match self {
            Self::System(NO_CODEC) => {
                Refused::Picture("Windows has no reader for this kind of picture.")
            }
            // Which says nothing about the picture.
            Self::System(NO_MEMORY | NOT_ENOUGH_MEMORY | OVER_LIMIT) => Refused::Crashed,
            Self::System(_) => why,
            Self::Given(why) => why,
        }
    }
}

/// Keeps WinRT going on this thread. Not undone while an operation still
/// runs that was given up, as its code could go from under it.
struct Apartment {
    begun: bool,
    stuck: Option<Arc<Gate>>,
}

impl Apartment {
    fn new() -> Result<Self, Refused> {
        const MULTITHREADED: i32 = 1;
        // SAFETY: undone on this same thread, where a `Reader` has to stay.
        let result = unsafe { RoInitialize(MULTITHREADED) };
        if result < 0 && result != CHANGED_MODE {
            return Err(MISSING);
        }
        Ok(Self {
            begun: result >= 0,
            stuck: None,
        })
    }

    fn is_stuck(&mut self) -> bool {
        self.stuck.take_if(|gate| gate.wait(Duration::ZERO));
        self.stuck.is_some()
    }

    /// Waits for an operation, asleep, and gives what it made.
    fn wait(&mut self, operation: &Object, id: GUID, until: &Until) -> Result<Object, Fault> {
        type SetCompleted = unsafe extern "system" fn(This, This) -> HRESULT;
        const COMPLETED: u32 = 1;
        // How long one told to stop is given to do so.
        const GRACE: Duration = Duration::from_secs(3);
        let gate = Arc::new(Gate::default());
        let info = operation.query(&ASYNC_INFO)?;
        {
            let handler = Handler::object(id, gate.clone());
            // SAFETY: the function is at that place of every operation, and
            // the system counts its own hold on the handler. One that has
            // ended already calls it at once.
            ok(unsafe {
                operation.slot::<SetCompleted>(at::SET_COMPLETED)(
                    operation.0.as_ptr(),
                    handler.0.as_ptr(),
                )
            })?;
        }
        loop {
            let left = until.end.saturating_duration_since(Instant::now());
            if gate.wait(left.min(Until::STEP)) {
                break;
            }
            if let Err(why) = until.check() {
                type Cancel = unsafe extern "system" fn(This) -> HRESULT;
                // SAFETY: the function is at that place of an IAsyncInfo.
                unsafe { info.slot::<Cancel>(at::CANCEL)(info.0.as_ptr()) };
                if !gate.wait(GRACE) {
                    self.stuck = Some(gate);
                }
                return Err(Fault::Given(why));
            }
        }
        // SAFETY: the places are those of an IAsyncInfo and of an operation
        // that makes an object, which each one waited for here does.
        unsafe {
            if info.number(at::STATUS)? != COMPLETED {
                // Its own reason is what asking for the result answers.
                return Err(operation
                    .object(at::GET_RESULTS)
                    .err()
                    .unwrap_or(FAILED)
                    .into());
            }
            Ok(operation.object(at::GET_RESULTS)?)
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.begun && !self.is_stuck() {
            // SAFETY: matches the call that began it, on the same thread.
            unsafe { RoUninitialize() };
        }
    }
}

pub struct Reader {
    engine: Object,
    languages: Vec<String>,
    // The longest side of a picture the engine takes.
    side: u32,
    // Last, as everything above has to be let go before it.
    apartment: Apartment,
}

impl Reader {
    pub fn new() -> Result<Self, Refused> {
        let apartment = Apartment::new()?;
        let statics =
            factory("Windows.Media.Ocr.OcrEngine", &ENGINE_STATICS).map_err(|_| MISSING)?;
        // SAFETY: the places are those of an IOcrEngineStatics and what it
        // gives: a list of ILanguage, and an engine or nothing.
        unsafe {
            let there = statics
                .object(at::AVAILABLE_LANGUAGES)
                .and_then(|l| l.items())
                .map_err(|_| MISSING)?;
            let languages: Vec<_> = there
                .iter()
                .map(|l| l.text(at::LANGUAGE_TAG).unwrap_or_default())
                .collect();
            // In the first language of the person's that can be read, or else
            // English, or else any.
            let english = languages.iter().position(|l| l.starts_with("en"));
            let engine = statics
                .object(at::CREATE_FROM_PROFILE)
                .or_else(|why| {
                    let language = there.get(english.unwrap_or(0)).ok_or(why)?;
                    statics.object_from(at::CREATE_FROM_LANGUAGE, language)
                })
                .map_err(|_| Refused::NoLanguage)?;
            let side = statics.number(at::MAX_IMAGE_DIMENSION).unwrap_or(0);
            Ok(Self {
                engine,
                languages,
                // What the first versions took, if it does not say.
                side: if side == 0 { 2600 } else { side },
                apartment,
            })
        }
    }

    pub fn languages(&self) -> Vec<String> {
        self.languages.clone()
    }

    pub fn read(&mut self, bytes: Vec<u8>, _: Picture, until: &Until) -> Result<String, Refused> {
        if self.apartment.is_stuck() {
            return Err(STUCK);
        }
        let stream = stream(bytes).map_err(|why| Fault::from(why).or(super::UNREADABLE))?;
        let bitmap = self.decode(&stream, until)?;
        self.recognize(&bitmap, until).map_err(|why| why.or(UNREAD))
    }

    /// Unpacks the picture the right way up, no larger than need be.
    fn decode(&mut self, stream: &Object, until: &Until) -> Result<Object, Refused> {
        let decoder = factory("Windows.Graphics.Imaging.BitmapDecoder", &DECODER_STATICS)
            .map_err(|_| MISSING)?;
        let mut decode = || {
            // SAFETY: the places are those of the interfaces asked for.
            unsafe {
                let opened = decoder.object_from(at::CREATE_DECODER, stream)?;
                let opened = self.apartment.wait(&opened, DECODER_DONE, until)?;
                let frame = opened.query(&FRAME)?;
                // The system may see another size than the header read here.
                let width = frame.number(at::PIXEL_WIDTH)?;
                let height = frame.number(at::PIXEL_HEIGHT)?;
                if width == 0 || height == 0 {
                    return Err(Fault::Given(UNDECODED));
                }
                if u64::from(width) * u64::from(height) > super::MOST_PIXELS {
                    return Err(Fault::Given(Refused::Picture("The picture is too large.")));
                }
                let transform = transform((width, height), self.side)?;
                self.apartment
                    .wait(&unpack(&frame, &transform)?, BITMAP_DONE, until)
            }
        };
        decode().map_err(|why| why.or(UNDECODED))
    }

    fn recognize(&mut self, bitmap: &Object, until: &Until) -> Result<String, Fault> {
        // SAFETY: the places are those of an IOcrEngine, its IOcrResult and
        // the list of IOcrLine in it.
        unsafe {
            let reading = self.engine.object_from(at::RECOGNIZE, bitmap)?;
            let result = self.apartment.wait(&reading, RESULT_DONE, until)?;
            let mut text = String::new();
            for line in result.object(at::LINES)?.items()? {
                text += &line.text(at::LINE_TEXT)?;
                text.push('\n');
            }
            Ok(text)
        }
    }
}

/// A stream over a copy of the bytes, no more than 4 GB.
pub(crate) fn memory(bytes: &[u8]) -> Result<Object, HRESULT> {
    let length = u32::try_from(bytes.len()).map_err(|_| NO_MEMORY)?;
    // SAFETY: the bytes are copied.
    NonNull::new(unsafe { SHCreateMemStream(bytes.as_ptr(), length) })
        .map(Object)
        .ok_or(NO_MEMORY)
}

/// The same as WinRT reads from it.
fn stream(bytes: Vec<u8>) -> Result<Object, HRESULT> {
    let copy = memory(&bytes)?;
    // SAFETY: the stream made over the copy holds on to it.
    Object::made(|out| unsafe {
        CreateRandomAccessStreamOverStream(copy.0.as_ptr(), 0, &RANDOM_ACCESS_STREAM, out)
    })
}

/// How the pixels are to be scaled, which comes before any turning, so the
/// size is the stored one.
fn transform((width, height): (u32, u32), side: u32) -> Result<Object, HRESULT> {
    // Weighs every pixel, so thin strokes stay.
    const FANT: u32 = 3;
    let class = Text::new("Windows.Graphics.Imaging.BitmapTransform")?;
    // SAFETY: the name lives through the call, and the places are those of
    // the interface asked for.
    unsafe {
        let transform = Object::made(|out| RoActivateInstance(class.0, out))?.query(&TRANSFORM)?;
        let to = super::fit(width, height, side);
        if to != (width, height) {
            transform.set(at::SET_SCALED_WIDTH, to.0)?;
            transform.set(at::SET_SCALED_HEIGHT, to.1)?;
            transform.set(at::SET_INTERPOLATION, FANT)?;
        }
        Ok(transform)
    }
}

/// Begins to unpack the pixels in the form the engine takes.
fn unpack(frame: &Object, transform: &Object) -> Result<Object, HRESULT> {
    // The format, alpha, transform, whether to turn it as the camera asked,
    // and whether to match colours.
    type Transformed =
        unsafe extern "system" fn(This, i32, i32, This, i32, i32, *mut This) -> HRESULT;
    const BGRA8: i32 = 87;
    const PREMULTIPLIED: i32 = 0;
    let frame = frame.query(&FRAME_TO_BITMAP)?;
    // SAFETY: the function is at that place of the interface asked for.
    Object::made(|out| unsafe {
        frame.slot::<Transformed>(at::TRANSFORMED)(
            frame.0.as_ptr(),
            BGRA8,
            PREMULTIPLIED,
            transform.0.as_ptr(),
            1,
            0,
            out,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_little_memory_is_not_a_damaged_picture() {
        for why in [NO_MEMORY, NOT_ENOUGH_MEMORY, OVER_LIMIT] {
            assert_eq!(Fault::from(why).or(UNDECODED), Refused::Crashed);
        }
        assert_eq!(Fault::from(FAILED).or(UNDECODED), UNDECODED);
    }
}
