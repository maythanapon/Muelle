//! What the log says about an interface that stopped answering: what it was
//! doing, noted by the dock itself, and what its thread waits for, which the
//! guard asks Windows. Without them a hang leaves no trace of its cause (#387).

use std::{
    ffi::c_void,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            Diagnostics::Debug::{
                CloseThreadWaitChainSession, GetThreadWaitChain,
                OPEN_THREAD_WAIT_CHAIN_SESSION_FLAGS, OpenThreadWaitChainSession,
                WAIT_CHAIN_THREAD_OPTIONS, WAITCHAIN_NODE_INFO, WCT_MAX_NODE_COUNT,
                WCT_OUT_OF_PROC_COM_FLAG, WCT_OUT_OF_PROC_CS_FLAG, WCT_OUT_OF_PROC_FLAG,
                WctAlpcType, WctComActivationType, WctComType, WctCriticalSectionType,
                WctMutexType, WctProcessWaitType, WctSendMessageType, WctSmbIoType,
                WctSocketIoType, WctStatusBlocked, WctStatusRunning, WctThreadType,
                WctThreadWaitType,
            },
            Threading::{
                CreateEventW, EVENT_MODIFY_STATE, GetCurrentThreadId, INFINITE, OpenEventW,
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, RegisterWaitForSingleObject, SetEvent,
                WT_EXECUTEDEFAULT,
            },
        },
    },
    core::{BOOL, HSTRING, Owned, PWSTR},
};

/// What the interface thread is doing; empty between messages.
static DOING: Mutex<&'static str> = Mutex::new("");
/// The interface's thread, which calls [`answer`].
static INTERFACE: AtomicU32 = AtomicU32::new(0);

/// Notes `what` as the thing being done; returns what was before it.
pub fn doing(what: &'static str) -> &'static str {
    DOING
        .lock()
        .map_or("", |mut doing| std::mem::replace(&mut *doing, what))
}

fn hung_event(pid: u32) -> HSTRING {
    HSTRING::from(format!("Local\\Muelle.Hung.{pid}"))
}

/// Has a thread of the system's pool answer the guard's [`ask`]: the interface
/// cannot. For the life of the process; no thread waits meanwhile. Call it on
/// the interface's thread.
pub fn answer() -> windows::core::Result<()> {
    // SAFETY: Reads the calling thread's id.
    INTERFACE.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    // SAFETY: The event is never closed, so it outlives its wait, and the
    // callback uses no pointer.
    unsafe {
        let event = CreateEventW(None, false, false, &hung_event(std::process::id()))?;
        let mut wait = HANDLE::default();
        RegisterWaitForSingleObject(
            &mut wait,
            event,
            Some(answered),
            None,
            INFINITE,
            WT_EXECUTEDEFAULT,
        )
    }
}

unsafe extern "system" fn answered(_: *mut c_void, _: bool) {
    let doing = DOING.lock().map_or("?", |doing| *doing);
    muelle_shell::log::line(&if doing.is_empty() {
        "bloqueo: la interfaz estaba entre dos acciones".to_owned()
    } else {
        format!("bloqueo: la interfaz estaba en «{doing}»")
    });
    // Written before touching the thread, in case that goes wrong.
    muelle_shell::log::flush();
    #[cfg(target_arch = "x86_64")]
    match stack::of(INTERFACE.load(Ordering::Relaxed)) {
        Ok(calls) => muelle_shell::log::line(&format!("bloqueo: la interfaz está en: {calls}")),
        Err(error) => muelle_shell::log::line(&format!("bloqueo: pila ilegible: {error}")),
    }
    muelle_shell::log::flush();
}

/// Where a thread of this process is. The wait chain only says "blocked" for a
/// wait inside a driver or the graphics (#464); the libraries in the stack say
/// whose it is.
#[cfg(target_arch = "x86_64")]
mod stack {
    use windows::{
        Win32::{
            Foundation::{HANDLE, HMODULE},
            System::{
                Diagnostics::Debug::{
                    CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_INTEGER_AMD64, GetThreadContext,
                    RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
                },
                LibraryLoader::{
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                    GetModuleHandleExW,
                },
                Threading::{
                    OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
                    THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
                },
            },
        },
        core::{Owned, PCWSTR},
    };

    const DEPTH: usize = 24;

    /// The processor writes the context to an address aligned to 16 bytes.
    #[repr(align(16))]
    struct Aligned(CONTEXT);

    /// The calls `thread` is in, innermost first, as library+offset.
    pub fn of(thread: u32) -> windows::core::Result<String> {
        let mut calls = [0u64; DEPTH];
        // SAFETY: A thread of this process, resumed as soon as it was read.
        unsafe {
            let handle = Owned::new(OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                false,
                thread,
            )?);
            if SuspendThread(*handle) == u32::MAX {
                return Err(windows::core::Error::from_thread());
            }
            // Nothing here may allocate: the thread may hold the heap's lock.
            let read = walk(*handle, &mut calls);
            ResumeThread(*handle);
            read?;
        }
        Ok(calls
            .iter()
            .take_while(|call| **call != 0)
            .map(|call| name(*call))
            .collect::<Vec<_>>()
            .join(" < "))
    }

    unsafe fn walk(thread: HANDLE, calls: &mut [u64; DEPTH]) -> windows::core::Result<()> {
        let mut context = Aligned(CONTEXT {
            ContextFlags: CONTEXT_CONTROL_AMD64 | CONTEXT_INTEGER_AMD64,
            ..Default::default()
        });
        // SAFETY: The thread is suspended, so its stack stays as the context
        // says while Windows' own unwind data is followed.
        unsafe {
            GetThreadContext(thread, &mut context.0)?;
            for call in calls {
                let at = context.0.Rip;
                if at == 0 {
                    break;
                }
                *call = at;
                let mut base = 0;
                let function = RtlLookupFunctionEntry(at, &mut base, None);
                if function.is_null() {
                    // A function that keeps nothing on the stack but the return.
                    context.0.Rip = *(context.0.Rsp as *const u64);
                    context.0.Rsp += 8;
                } else {
                    let (mut data, mut frame) = (std::ptr::null_mut(), 0);
                    RtlVirtualUnwind(
                        UNW_FLAG_NHANDLER,
                        base,
                        at,
                        function,
                        &mut context.0,
                        &mut data,
                        &mut frame,
                        None,
                    );
                }
            }
        }
        Ok(())
    }

    /// The file name alone: a full path may carry the user's name.
    fn name(address: u64) -> String {
        let mut module = HMODULE::default();
        let mut path = [0u16; 512];
        // SAFETY: With these flags the "name" is only an address to look up.
        let length = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(address as *const u16),
                &mut module,
            )
            .map_or(0, |()| GetModuleFileNameW(Some(module), &mut path))
        };
        let path = String::from_utf16_lossy(&path[..length as usize]);
        match path.rsplit('\\').next() {
            Some(name) if !name.is_empty() => {
                format!("{name}+{:x}", address - module.0 as u64)
            }
            _ => "?".to_owned(),
        }
    }
}

/// From the guard: has the dock `pid` log what it was doing, and logs what its
/// interface `thread` waits for.
pub fn explain(pid: u32, thread: u32) {
    // SAFETY: The name only contains a PID; the handle is closed on return.
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &hung_event(pid)) {
            let event = Owned::new(event);
            let _ = SetEvent(*event);
        }
    }
    let waits = wait_chain(thread).unwrap_or_else(|error| format!("no se pudo leer: {error}"));
    muelle_shell::log::line(&format!("bloqueo: la interfaz espera a: {waits}"));
}

/// What `thread` waits for, and what that waits for in turn, across processes.
fn wait_chain(thread: u32) -> windows::core::Result<String> {
    let mut nodes = [WAITCHAIN_NODE_INFO::default(); WCT_MAX_NODE_COUNT as usize];
    let mut count = WCT_MAX_NODE_COUNT;
    let mut cycle = BOOL::default();
    // SAFETY: A synchronous query into arrays of the stated size; the session
    // is closed once.
    let read = unsafe {
        let session = OpenThreadWaitChainSession(OPEN_THREAD_WAIT_CHAIN_SESSION_FLAGS(0), None);
        if session.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let read = GetThreadWaitChain(
            session,
            None,
            WAIT_CHAIN_THREAD_OPTIONS(
                WCT_OUT_OF_PROC_FLAG.0 | WCT_OUT_OF_PROC_COM_FLAG.0 | WCT_OUT_OF_PROC_CS_FLAG.0,
            ),
            thread,
            &raw mut count,
            nodes.as_mut_ptr(),
            &raw mut cycle,
        );
        CloseThreadWaitChainSession(session);
        read
    };
    read?;
    let count = (count as usize).min(nodes.len());
    let mut chain: Vec<String> = nodes[..count].iter().map(describe).collect();
    if cycle.as_bool() {
        chain.push("(bloqueo mutuo)".into());
    }
    Ok(chain.join(" > "))
}

fn describe(node: &WAITCHAIN_NODE_INFO) -> String {
    let status = node.ObjectStatus;
    if node.ObjectType == WctThreadType {
        // SAFETY: The type says which member of the union is set.
        let thread = unsafe { node.Anonymous.ThreadObject };
        let state = match status {
            s if s == WctStatusBlocked => "bloqueado".to_owned(),
            s if s == WctStatusRunning => "en marcha".to_owned(),
            s => format!("estado {}", s.0),
        };
        return format!(
            "hilo {} de {} ({state})",
            thread.ThreadId,
            program(thread.ProcessId)
        );
    }
    let kind = match node.ObjectType {
        t if t == WctCriticalSectionType => "sección crítica",
        t if t == WctSendMessageType => "mensaje a otra ventana",
        t if t == WctMutexType => "mutex",
        t if t == WctAlpcType => "llamada ALPC",
        t if t == WctComType => "llamada COM",
        t if t == WctComActivationType => "activación COM",
        t if t == WctThreadWaitType => "fin de un hilo",
        t if t == WctProcessWaitType => "fin de un proceso",
        t if t == WctSocketIoType => "red",
        t if t == WctSmbIoType => "carpeta de red",
        t => return format!("objeto {} (estado {})", t.0, status.0),
    };
    kind.to_owned()
}

/// The file name alone: a full path may carry the user's name.
fn program(pid: u32) -> String {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: The buffer has the stated size; the handle is closed once.
    let read = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).and_then(|process| {
            let read = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &raw mut length,
            );
            let _ = CloseHandle(process);
            read
        })
    };
    let path = String::from_utf16_lossy(&path[..length as usize]);
    match path.rsplit('\\').next() {
        Some(name) if read.is_ok() => name.to_owned(),
        _ => format!("pid {pid}"),
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    use super::*;

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_stack_names_the_libraries_a_thread_is_in() -> anyhow::Result<()> {
        let (send, receive) = mpsc::channel();
        let (wake, asleep) = mpsc::channel::<()>();
        let waiting = thread::spawn(move || {
            // SAFETY: Reads the calling thread's id.
            let _ = send.send(unsafe { GetCurrentThreadId() });
            let _ = asleep.recv();
        });
        let id = receive.recv()?;
        thread::sleep(Duration::from_millis(100));
        let calls = stack::of(id);
        // It goes on as before.
        drop(wake);
        assert!(waiting.join().is_ok());
        let calls = calls?;
        println!("{calls}");
        assert!(calls.starts_with("ntdll.dll+"), "{calls}");
        assert!(calls.contains("muelle"), "{calls}");
        assert!(!calls.contains(['\\', '/']), "{calls}");
        Ok(())
    }

    #[test]
    fn the_wait_chain_names_what_a_blocked_thread_waits_for() -> anyhow::Result<()> {
        // SAFETY: The mutex outlives the thread, which is joined.
        let mutex = unsafe { Owned::new(CreateMutexW(None, true, None)?) };
        let handle = mutex.0 as isize;
        let (send, receive) = mpsc::channel();
        let blocked = thread::spawn(move || unsafe {
            let _ = send.send(GetCurrentThreadId());
            let mutex = HANDLE(handle as *mut _);
            WaitForSingleObject(mutex, 10_000);
            let _ = ReleaseMutex(mutex);
        });
        let id = receive.recv()?;
        thread::sleep(Duration::from_millis(200));
        let chain = wait_chain(id);
        unsafe { ReleaseMutex(*mutex)? };
        assert!(blocked.join().is_ok());
        let chain = chain?;
        println!("{chain}");
        assert!(
            chain.contains("mutex") && chain.contains("bloqueado"),
            "{chain}"
        );
        assert!(chain.contains(&format!("hilo {id} de muelle")), "{chain}");
        Ok(())
    }
}
