//! What the system says about the computer and the helper, and the bounds it
//! puts on the helper.
use std::{
    process::Child,
    time::{Duration, Instant},
};

/// Why reading waits, by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    Battery,
    /// Other programs use over half the processor.
    Busy,
    /// A game, film or slides fill the screen. Only Windows tells.
    FullScreen,
}

/// Tells whether to wait, asked now and then.
#[derive(Default)]
pub struct Pauses {
    last: Option<Sample>,
    busy: bool,
}

struct Sample {
    at: Instant,
    taken: Taken,
    own: Duration,
}

/// What the processors have done since the start, in any one unit.
#[derive(Clone, Copy, Debug)]
struct Taken {
    busy: u64,
    all: u64,
}

impl Pauses {
    /// `own` is the processor time of what reads pictures, so far.
    pub fn ask(&mut self, own: Duration) -> Option<Pause> {
        self.measure(own);
        if on_battery() {
            Some(Pause::Battery)
        } else if full_screen() {
            Some(Pause::FullScreen)
        } else {
            self.busy.then_some(Pause::Busy)
        }
    }

    fn measure(&mut self, own: Duration) {
        let Some(taken) = taken() else { return };
        let now = Sample {
            at: Instant::now(),
            taken,
            own,
        };
        if let Some(last) = &self.last {
            let long = now.at.duration_since(last.at);
            // Shorter says little.
            if long < Duration::from_secs(5) {
                return;
            }
            // Longer is about a time when nobody asked.
            self.busy = long < Duration::from_secs(300) && others(last, &now, cores()) > 0.5;
        }
        self.last = Some(now);
    }
}

fn cores() -> f64 {
    std::thread::available_parallelism().map_or(1., |n| n.get() as f64)
}

/// The share of all processors that other programs had in between.
fn others(before: &Sample, after: &Sample, cores: f64) -> f64 {
    let all = after.taken.all.saturating_sub(before.taken.all);
    let busy = after.taken.busy.saturating_sub(before.taken.busy);
    let long = after.at.duration_since(before.at).as_secs_f64();
    if all == 0 || long <= 0. {
        return 0.;
    }
    let own = after.own.saturating_sub(before.own).as_secs_f64();
    busy as f64 / all as f64 - own / (long * cores)
}

#[cfg(target_os = "linux")]
fn taken() -> Option<Taken> {
    taken_in(&std::fs::read_to_string("/proc/stat").ok()?)
}

/// The first line counts user, nice, system, idle, waiting for a disk, two
/// kinds of interrupts, and what went to other virtual machines. What runs
/// last in line, as reading does, is under nice, and gives way to anything.
#[cfg(any(target_os = "linux", test))]
fn taken_in(stat: &str) -> Option<Taken> {
    let mut words = stat.lines().next()?.split_whitespace();
    words.next().filter(|&w| w == "cpu")?;
    let n: Vec<u64> = words.take(8).map_while(|w| w.parse().ok()).collect();
    let [user, _, system, _, _, irq, soft, ..] = n[..] else {
        return None;
    };
    Some(Taken {
        busy: user + system + irq + soft,
        all: n.iter().sum(),
    })
}

#[cfg(target_os = "macos")]
fn taken() -> Option<Taken> {
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn mach_host_self() -> u32;
        fn mach_port_deallocate(task: u32, port: u32) -> i32;
        fn host_statistics(host: u32, flavor: i32, info: *mut u32, count: *mut u32) -> i32;
    }
    const HOST_CPU_LOAD_INFO: i32 = 3;
    // Ticks of user, system, idle and nice.
    let mut ticks = [0_u32; 4];
    let mut count = ticks.len() as u32;
    // SAFETY: the kernel fills no more than `count` says there is room for,
    // and the right to the host is given back once.
    let ok = unsafe {
        let host = mach_host_self();
        let ok = host_statistics(host, HOST_CPU_LOAD_INFO, ticks.as_mut_ptr(), &mut count);
        mach_port_deallocate(mach_task_self_, host);
        ok
    };
    let [user, system, idle, nice] = ticks.map(u64::from);
    (ok == 0 && count == 4).then_some(Taken {
        busy: user + system + nice,
        all: user + system + nice + idle,
    })
}

#[cfg(windows)]
fn taken() -> Option<Taken> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    // SAFETY: three places to write to.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = |t: FILETIME| u64::from(t.dwLowDateTime) | u64::from(t.dwHighDateTime) << 32;
    // The time idle is part of the kernel's.
    let all = ticks(kernel) + ticks(user);
    Some(Taken {
        busy: all.saturating_sub(ticks(idle)),
        all,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn taken() -> Option<Taken> {
    None
}

#[cfg(target_os = "linux")]
fn on_battery() -> bool {
    drained(std::path::Path::new("/sys/class/power_supply"))
}

/// Whether a battery is being used up with no other power there. One of a
/// mouse or a headset does not count.
#[cfg(target_os = "linux")]
fn drained(supplies: &std::path::Path) -> bool {
    let mut using = false;
    for supply in std::fs::read_dir(supplies).into_iter().flatten().flatten() {
        let read = |name| std::fs::read_to_string(supply.path().join(name)).unwrap_or_default();
        if read("type").trim() == "Battery" {
            using |= read("status").trim() == "Discharging" && read("scope").trim() != "Device";
        } else if read("online").trim() == "1" {
            return false;
        }
    }
    using
}

#[cfg(target_os = "macos")]
fn on_battery() -> bool {
    use objc2::{msg_send, rc::autoreleasepool, runtime::AnyClass, runtime::AnyObject, sel};
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }
    // What it says when there is no end to the power. Below nothing too is
    // that it does not know yet how long the battery lasts.
    const UNLIMITED: f64 = -2.;
    // SAFETY: a plain question.
    if unsafe { IOPSGetTimeRemainingEstimate() } != UNLIMITED {
        return true;
    }
    // Low Power Mode, which macOS 12 has and the person can also want plugged in.
    autoreleasepool(|_| {
        // SAFETY: the messages are those of NSProcessInfo.
        unsafe {
            let Some(class) = AnyClass::get(c"NSProcessInfo") else {
                return false;
            };
            let info: *mut AnyObject = msg_send![class, processInfo];
            if info.is_null() {
                return false;
            }
            let ask = sel!(isLowPowerModeEnabled);
            let knows: bool = msg_send![info, respondsToSelector: ask];
            knows && msg_send![info, isLowPowerModeEnabled]
        }
    })
}

#[cfg(windows)]
fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: all numbers, and filled by the call.
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    // 0 is on battery, 1 plugged in, 255 not known.
    ok != 0 && status.ACLineStatus == 0
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn on_battery() -> bool {
    false
}

#[cfg(windows)]
fn full_screen() -> bool {
    use windows_sys::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    let mut state = 0;
    // SAFETY: a place to write to.
    let ok = unsafe { SHQueryUserNotificationState(&mut state) };
    ok >= 0
        && [
            QUNS_BUSY,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
        ]
        .contains(&state)
}

#[cfg(not(windows))]
fn full_screen() -> bool {
    false
}

/// The memory another process holds and the processor time it took. Where the
/// system keeps the limit on memory itself, as Windows does, no memory.
#[cfg(target_os = "linux")]
pub fn process(child: &Child) -> Option<(u64, Duration)> {
    // Its time is under nice, which is not counted. See `taken_in`.
    let memory = crate::system::memory_of(&child.id().to_string())?;
    Some((memory, Duration::ZERO))
}

#[cfg(target_os = "macos")]
pub fn process(child: &Child) -> Option<(u64, Duration)> {
    unsafe extern "C" {
        fn proc_pid_rusage(process: i32, flavor: i32, info: *mut u64) -> i32;
        // The numerator and denominator that make nanoseconds of its ticks.
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    }
    // The first form of the structure: a number of 16 bytes, then user and
    // system time, and as the tenth the memory Activity Monitor shows.
    const RUSAGE_INFO_V0: i32 = 0;
    let mut info = [0_u64; 64];
    let mut base = [0_u32; 2];
    // SAFETY: there is far more room than that form takes.
    let ok = unsafe {
        proc_pid_rusage(child.id() as i32, RUSAGE_INFO_V0, info.as_mut_ptr()) == 0
            && mach_timebase_info(&mut base) == 0
    };
    if !ok {
        return None;
    }
    let ticks = u128::from(info[2]) + u128::from(info[3]);
    let nanos = ticks * u128::from(base[0]) / u128::from(base[1].max(1));
    Some((info[9], Duration::from_nanos(nanos as u64)))
}

#[cfg(windows)]
pub fn process(child: &Child) -> Option<(u64, Duration)> {
    let handle = std::os::windows::io::AsRawHandle::as_raw_handle(child);
    // SAFETY: the child holds the handle of its process.
    unsafe { crate::system::cpu_time_of(handle) }.map(|time| (0, time))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn process(_: &Child) -> Option<(u64, Duration)> {
    None
}

/// Puts this process behind everything else. Windows does so as it starts it.
/// For the first thread, before it does anything.
pub fn last_in_line() {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, priority: i32) -> i32;
        }
        // SAFETY: plain system calls, for this process.
        unsafe {
            setpriority(0, 0, 19);
            // As work that may take a while. Not as background work, which the
            // system puts on the slow cores of Apple silicon, where a page may
            // take too long.
            // What Vision does for this thread takes this over from it.
            #[cfg(target_os = "macos")]
            {
                unsafe extern "C" {
                    fn pthread_set_qos_class_self_np(class: u32, below: i32) -> i32;
                }
                const QOS_CLASS_UTILITY: u32 = 0x11;
                pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
            }
        }
    }
    // Windows shows the pointer as busy for a program with windows until that
    // asks for its first message. This one has no windows, so it sends itself
    // one to ask for.
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_NULL,
            },
        };
        // SAFETY: a structure of numbers to write to. Looking for a message
        // first makes the queue, and none is waited for that was not sent.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            if PostThreadMessageW(GetCurrentThreadId(), WM_NULL, 0, 0) != 0 {
                GetMessageW(&mut message, std::ptr::null_mut(), 0, 0);
            }
        }
    }
}

/// Have a program start in no folder of the person, as a drive with the folder
/// a program is in cannot be ejected.
#[cfg(windows)]
pub fn step_off(command: &mut std::process::Command) {
    if let Some(away) = std::env::var_os("SystemRoot") {
        command.current_dir(away);
    }
}

/// Bounds the memory of a process, and ends it when what is given back is let
/// go. The system does that for an app that dies.
#[cfg(windows)]
pub fn job(child: &Child, memory: u64) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the structure is all numbers and as large as is said, and the
    // handles are open: the job's is owned as soon as there is one.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        // The last keeps Windows from showing a crash to the person.
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.ProcessMemoryLimit = memory as usize;
        let set = SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        );
        if set == 0 || AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_other_programs_use_is_told_apart() {
        let before = taken_in("cpu  100 50 100 700 20 5 5 0 0 0\ncpu0 1\n").unwrap();
        assert_eq!((before.busy, before.all), (210, 980));
        assert!(taken_in("cpu 1 2\n").is_none() && taken_in("").is_none());

        let at = Instant::now();
        let sample = |secs, busy, own| Sample {
            at: at + Duration::from_secs(secs),
            taken: Taken {
                busy,
                all: secs * 400,
            },
            own: Duration::from_secs(own),
        };
        // Ten seconds of four processors, three of them busy, one of those
        // with pictures.
        let share = others(&sample(0, 0, 0), &sample(10, 3000, 10), 4.);
        assert!((share - 0.5).abs() < 1e-9, "{share}");
        assert_eq!(others(&sample(1, 5, 0), &sample(1, 5, 0), 4.), 0.);
    }

    #[test]
    fn this_computer_answers() {
        let first = taken().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        let then = taken().unwrap();
        assert!(first.all > 0 && then.all >= first.all && then.busy <= then.all);
        println!(
            "battery {}, full screen {}, {first:?} then {then:?}",
            on_battery(),
            full_screen()
        );
        // Nothing is known before the first five seconds are over.
        let mut pauses = Pauses::default();
        assert_ne!(pauses.ask(Duration::ZERO), Some(Pause::Busy));
        assert!(!pauses.busy && pauses.last.is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_battery_in_use_is_told_from_the_rest() {
        let root = std::env::temp_dir().join(format!("bit-power-{}", std::process::id()));
        let put = |supply: &str, files: &[(&str, &str)]| {
            let folder = root.join(supply);
            std::fs::create_dir_all(&folder).unwrap();
            for (name, text) in files {
                std::fs::write(folder.join(name), format!("{text}\n")).unwrap();
            }
        };
        assert!(!drained(&root));
        let mouse = [
            ("type", "Battery"),
            ("status", "Discharging"),
            ("scope", "Device"),
        ];
        put("mouse", &mouse);
        assert!(!drained(&root));
        put("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        put("AC", &[("type", "Mains"), ("online", "0")]);
        assert!(drained(&root));
        put("AC", &[("online", "1")]);
        assert!(!drained(&root));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
