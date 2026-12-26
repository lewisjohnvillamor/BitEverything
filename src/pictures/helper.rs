//! The process that reads pictures, and the app's side of it.
//!
//! It is given pictures through its input and never a path. Everything is
//! little endian. A picture: its number and length, four bytes each, and its
//! bytes. An answer: the number, one byte that says what it is, the length of
//! the text, and the text. Before the first picture the helper says `HELLO`,
//! and an answer numbered 0 that tells whether it can read at all. Neither
//! side trusts a length or a number of the other.
use super::{Engine, machine};
use crate::ocr::{self, LONGEST, MOST_BYTES, MOST_TEXT, Refused};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel},
    },
    time::{Duration, Instant},
};

/// The argument that makes the app the helper.
pub const ASK: &str = "--read-pictures";

// Another version of the app, put in place while this one ran, has to say
// something else here if any of this changes.
const HELLO: &[u8; 8] = b"BitRead1";

const TEXT: u8 = 0;
const UNREADABLE: u8 = 1;
const LATE: u8 = 2;
const ENGINE: u8 = 3;
const NO_LANGUAGE: u8 = 4;
const CRASHED: u8 = 5;

// The helper ends by itself after this long without a picture. The app ends
// it much sooner, so this is for an app that hangs.
const IDLE: Duration = Duration::from_secs(300);
// A new one is started after this many pictures, for whatever the system's
// recognition may leave behind.
const PICTURES: u32 = 500;

/// Reads pictures for the app that started this process, until it ends.
pub fn serve() -> ! {
    machine::last_in_line();
    let (tx, rx) = sync_channel(0);
    // Always reading, so the end of the app is seen while a picture is read.
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(picture) = take_picture(&mut input) {
            if tx.send(picture).is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    let mut out = io::stdout().lock();
    // Goes out with the first answer.
    let _ = out.write_all(HELLO);
    let mut answer = |number: u32, read: &Result<String, Refused>| {
        if put_answer(&mut out, number, read).is_err() {
            std::process::exit(0);
        }
    };
    let mut reader = match ocr::Reader::new() {
        Ok(reader) => reader,
        Err(why) => {
            answer(0, &Err(why));
            std::process::exit(0);
        }
    };
    answer(0, &Ok(String::new()));
    while let Ok((number, picture)) = rx.recv_timeout(IDLE) {
        let read = reader.read_bytes(picture, &|| false);
        answer(number, &read);
        // It may still be at the picture it gave up, be out of memory, or not
        // work any more.
        if matches!(
            read,
            Err(Refused::Late | Refused::Crashed | Refused::Engine(_))
        ) {
            break;
        }
    }
    std::process::exit(0)
}

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut held = [0; 4];
    from.read_exact(&mut held)?;
    Ok(u32::from_le_bytes(held))
}

/// Reads what its length says, or fails if that is over `most`. Room is made
/// for what comes, not for what is promised.
fn sized(from: &mut impl Read, most: u64) -> io::Result<Vec<u8>> {
    let length = u64::from(number(from)?);
    if length > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut held = vec![];
    from.take(length).read_to_end(&mut held)?;
    if held.len() as u64 != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(held)
}

fn take_picture(from: &mut impl Read) -> io::Result<(u32, Vec<u8>)> {
    Ok((number(from)?, sized(from, MOST_BYTES)?))
}

fn put_answer(to: &mut impl Write, n: u32, read: &Result<String, Refused>) -> io::Result<()> {
    let (what, text) = match read {
        Ok(text) => (TEXT, text.as_str()),
        Err(Refused::Late) => (LATE, ""),
        Err(Refused::Engine(_)) => (ENGINE, ""),
        Err(Refused::NoLanguage) => (NO_LANGUAGE, ""),
        Err(Refused::Crashed) => (CRASHED, ""),
        Err(_) => (UNREADABLE, ""),
    };
    let mut frame = n.to_le_bytes().to_vec();
    frame.push(what);
    frame.extend((text.len() as u32).to_le_bytes());
    frame.extend(text.as_bytes());
    // All at once and past the buffer that waits for the end of a line.
    to.write_all(&frame)?;
    to.flush()
}

type Answer = (u32, Result<String, Refused>);

fn take_answer(from: &mut impl Read) -> io::Result<Answer> {
    let n = number(from)?;
    let mut what = [0];
    from.read_exact(&mut what)?;
    let text = sized(from, MOST_TEXT as u64)?;
    let read = match what[0] {
        TEXT => Ok(ocr::tidy(
            std::str::from_utf8(&text).map_err(|_| io::ErrorKind::InvalidData)?,
        )),
        UNREADABLE => Err(Refused::Picture(
            "The words in the picture could not be read.",
        )),
        LATE => Err(Refused::Late),
        ENGINE => Err(Refused::Engine(
            "The text recognition of this computer is missing or not working.",
        )),
        NO_LANGUAGE => Err(Refused::NoLanguage),
        CRASHED => Err(Refused::Crashed),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    Ok((n, read))
}

/// Another process that reads pictures. Started with the first one, and again
/// after it crashed or rested. Ends when dropped.
pub struct Helper {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// The most memory it may hold, in bytes.
    pub memory: u64,
    /// How long one picture may take before the helper is ended. It gives up
    /// by itself before.
    pub longest: Duration,
    /// How long it may take to begin, on a computer busy with other things.
    pub beginning: Duration,
    running: Option<Running>,
    used: Duration,
}

struct Running {
    child: Child,
    // Gone when the threads that carry them have ended.
    pictures: Sender<(u32, Arc<Vec<u8>>)>,
    answers: Receiver<Answer>,
    given: u32,
    used: Duration,
    // Ends the process when let go, even by the end of the app.
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// How often a wait looks up.
const STEP: Duration = Duration::from_millis(50);

/// Why no answer came.
enum Fault {
    Given(Refused),
    /// Maybe not the fault of the picture: the helper ended in order or ran
    /// out of memory, or the computer slept meanwhile. Worth a new helper.
    Again(Refused),
}

impl Helper {
    /// `program` has to call `serve` when its first argument is `ASK`.
    pub fn new(program: PathBuf) -> Self {
        Self {
            program,
            arguments: vec![ASK.into()],
            memory: 1 << 30,
            longest: LONGEST + Duration::from_secs(15),
            beginning: Duration::from_secs(60),
            running: None,
            used: Duration::ZERO,
        }
    }

    /// Starts it if need be, and tells whether it can read.
    pub fn ready(&mut self) -> Result<(), Refused> {
        self.start(&|| false)
    }

    /// The number of the process, while it runs.
    pub fn process(&self) -> Option<u32> {
        self.running.as_ref().map(|r| r.child.id())
    }

    fn start(&mut self, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), Refused> {
        if let Some(running) = &mut self.running
            && running.given < PICTURES
            && matches!(running.child.try_wait(), Ok(None))
        {
            return Ok(());
        }
        self.end();
        self.running = Some(self.begin().map_err(|_| {
            Refused::Engine("The part of the app that reads pictures could not be started.")
        })?);
        // One that cannot even say that much is broken itself.
        match self.wait(0, self.beginning, stop) {
            Ok(_) => Ok(()),
            Err(Fault::Given(why) | Fault::Again(why)) => {
                self.end();
                Err(match why {
                    Refused::Crashed | Refused::Late => {
                        Refused::Engine("The part of the app that reads pictures does not answer.")
                    }
                    why => why,
                })
            }
        }
    }

    fn begin(&self) -> io::Result<Running> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, IDLE_PRIORITY_CLASS};
            std::os::windows::process::CommandExt::creation_flags(
                &mut command,
                CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS,
            );
            machine::step_off(&mut command);
        }
        #[cfg(unix)]
        command.current_dir("/");
        let mut child = command.spawn()?;
        // Before it is given anything, so it never reads without limits.
        #[cfg(windows)]
        let job = match machine::job(&child, self.memory) {
            Ok(job) => job,
            Err(why) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(why);
            }
        };
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (pictures, rx) = channel::<(u32, Arc<Vec<u8>>)>();
        // No answer is held that nobody waits for: a helper that never stops
        // answering fills its own pipe.
        let (tx, answers) = sync_channel(0);
        let running = Running {
            child,
            pictures,
            answers,
            given: 0,
            used: Duration::ZERO,
            #[cfg(windows)]
            _job: job,
        };
        // Two threads, as either pipe can block for as long as the helper
        // likes. They end with it.
        std::thread::Builder::new().spawn(move || {
            let Some(mut input) = input else { return };
            for (n, picture) in rx {
                let mut head = n.to_le_bytes().to_vec();
                head.extend((picture.len() as u32).to_le_bytes());
                if input
                    .write_all(&head)
                    .and_then(|()| input.write_all(&picture))
                    .is_err()
                {
                    return;
                }
            }
        })?;
        std::thread::Builder::new().spawn(move || {
            let Some(mut output) = output else { return };
            let mut hello = [0; HELLO.len()];
            if output.read_exact(&mut hello).is_err() || hello != *HELLO {
                return;
            }
            while let Ok(answer) = take_answer(&mut output) {
                if tx.send(answer).is_err() {
                    return;
                }
            }
        })?;
        Ok(running)
    }

    /// Waits for the answer with that number.
    fn wait(
        &mut self,
        n: u32,
        longest: Duration,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Fault> {
        let Some(running) = &mut self.running else {
            return Err(Fault::Given(Refused::Crashed));
        };
        let mut waited = Duration::ZERO;
        let mut slept = false;
        let gone = |why, again| match again {
            true => Fault::Again(why),
            false => Fault::Given(why),
        };
        loop {
            if stop() {
                return Err(Fault::Given(Refused::Stopped));
            }
            let begun = Instant::now();
            let got = running.answers.recv_timeout(STEP);
            // Some clocks go on while the computer sleeps. That is not the
            // picture taking long.
            let took = begun.elapsed();
            slept |= took > Duration::from_secs(5);
            waited += took.min(Duration::from_secs(1));
            if let Some((memory, used)) = machine::process(&running.child) {
                self.used += used.saturating_sub(running.used);
                running.used = used;
                if memory > self.memory {
                    // The pictures before this one may have left it so.
                    return Err(gone(Refused::Crashed, running.given > 1));
                }
            }
            match got {
                Ok((m, read)) if m == n => {
                    // One that says so itself has run out of memory.
                    return read.map_err(|why| {
                        let again = slept && why == Refused::Late || why == Refused::Crashed;
                        gone(why, again)
                    });
                }
                // An answer to nothing that was asked.
                Ok(_) => return Err(Fault::Given(Refused::Crashed)),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if waited >= longest => {
                    return Err(gone(Refused::Late, slept));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // It is ending, or it wrote what is no answer and is still there.
        for _ in 0..100 {
            match running.child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                Ok(Some(status)) => {
                    return Err(gone(Refused::Crashed, slept || status.success()));
                }
                Err(_) => break,
            }
        }
        Err(Fault::Given(Refused::Crashed))
    }

    fn end(&mut self) {
        self.running = None;
    }
}

impl Engine for Helper {
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        if picture.len() as u64 > MOST_BYTES {
            return Err(Refused::Picture("The file is too large."));
        }
        let picture = Arc::new(picture);
        let mut again = true;
        loop {
            self.start(stop)?;
            let Some(running) = &mut self.running else {
                return Err(Refused::Crashed);
            };
            running.given += 1;
            let n = running.given;
            // If the thread is gone, so is the helper, which the wait finds.
            let _ = running.pictures.send((n, picture.clone()));
            let why = match self.wait(n, self.longest, stop) {
                Ok(text) => return Ok(text),
                // Said by a helper that goes on.
                Err(Fault::Given(why @ Refused::Picture(_))) => return Err(why),
                Err(Fault::Again(_)) if again => {
                    again = false;
                    self.end();
                    continue;
                }
                Err(Fault::Given(why) | Fault::Again(why)) => why,
            };
            // Whatever it is at is over, and the next picture gets a new one.
            self.end();
            return Err(why);
        }
    }

    fn used(&self) -> Duration {
        self.used
    }

    fn rest(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_back_as_sent_and_bad_ones_are_refused() {
        let mut out = vec![];
        put_answer(&mut out, 7, &Ok("Invoice 48213".into())).unwrap();
        let answer = take_answer(&mut &out[..]).unwrap();
        assert_eq!(answer, (7, Ok("Invoice 48213".into())));
        for end in 0..out.len() {
            assert!(take_answer(&mut &out[..end]).is_err());
        }
        let wrong = |at: usize, with: u8| {
            let mut bytes = out.clone();
            bytes[at] = with;
            take_answer(&mut &bytes[..]).is_err()
        };
        // Its kind, a length of 4 GB, and text that is none.
        assert!(wrong(4, 9) && wrong(8, 0xff) && wrong(9, 0xff));

        for why in [Refused::Late, Refused::NoLanguage, Refused::Crashed] {
            let mut out = vec![];
            put_answer(&mut out, 1, &Err(why)).unwrap();
            assert_eq!(take_answer(&mut &out[..]).unwrap(), (1, Err(why)));
        }

        let most = (MOST_BYTES as u32 + 1).to_le_bytes();
        let picture = [[1, 0, 0, 0], most].concat();
        assert!(take_picture(&mut &picture[..]).is_err());
        let picture = [1, 0, 0, 0, 2, 0, 0, 0, 8, 9];
        assert_eq!(take_picture(&mut &picture[..]).unwrap(), (1, vec![8, 9]));
    }
}
