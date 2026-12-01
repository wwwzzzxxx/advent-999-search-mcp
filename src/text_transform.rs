//! Optional user-supplied Python processing before get_page's output limits.
//!
//! This intentionally runs ordinary Python with the MCP user's permissions; it
//! is not a security sandbox. Text and code go through stdin, not process args.

use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_STDOUT: usize = 4 * 1024 * 1024;
const MAX_STDERR: usize = 16 * 1024;
const RUNNER: &str = "import json,sys; sys.stdin.reconfigure(encoding='utf-8'); sys.stdout.reconfigure(encoding='utf-8', newline='\\n'); sys.stderr.reconfigure(encoding='utf-8', newline='\\n'); _payload=json.load(sys.stdin); text=_payload['text']; exec(compile(_payload['code'], '<get_page python>', 'exec'))";
static PYTHON_SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

// A script may start other processes. Keep its descendants in an owned job or
// process group so timeouts, errors, and normal completion do not leave them
// running. This is lifecycle management, not an execution sandbox.
#[cfg(target_os = "windows")]
struct ProcessTree {
    _job: std::os::windows::io::OwnedHandle,
}

#[cfg(target_os = "windows")]
impl ProcessTree {
    fn attach(child: &tokio::process::Child) -> Result<Self, String> {
        use std::ffi::c_void;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        // The three small Win32 declarations avoid introducing a new runtime
        // dependency. These layouts match JOBOBJECT_* in the Windows SDK.
        #[repr(C)]
        struct BasicLimits {
            per_process_time: i64,
            per_job_time: i64,
            flags: u32,
            min_working_set: usize,
            max_working_set: usize,
            active_processes: u32,
            affinity: usize,
            priority: u32,
            scheduling: u32,
        }
        #[repr(C)]
        struct ExtendedLimits {
            basic: BasicLimits,
            io_counters: [u64; 6],
            process_memory: usize,
            job_memory: usize,
            peak_process_memory: usize,
            peak_job_memory: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
            fn SetInformationJobObject(
                job: *mut c_void,
                class: i32,
                info: *const c_void,
                len: u32,
            ) -> i32;
            fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        }
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(format!(
                "Cannot create Python process job: {}",
                std::io::Error::last_os_error()
            ));
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits: ExtendedLimits = unsafe { std::mem::zeroed() };
        limits.basic.flags = 0x0000_2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        let configured = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                9, // JobObjectExtendedLimitInformation
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if configured == 0 {
            return Err(format!(
                "Cannot configure Python process job: {}",
                std::io::Error::last_os_error()
            ));
        }
        let process = child
            .raw_handle()
            .ok_or("Python process exited before initialization")?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(format!(
                "Cannot attach Python process job: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self { _job: job })
    }
}

#[cfg(unix)]
struct ProcessTree(i32);

#[cfg(unix)]
impl ProcessTree {
    fn attach(child: &tokio::process::Child) -> Result<Self, String> {
        let id = child
            .id()
            .ok_or("Python process exited before initialization")?;
        Ok(Self(id as i32))
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}

async fn read_limited<R: AsyncRead + Unpin>(
    mut stream: R,
    limit: usize,
    fail_if_exceeded: bool,
) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|e| format!("Python output read failed: {e}"))?;
        if n == 0 {
            break;
        }
        let available = limit.saturating_sub(output.len());
        output.extend_from_slice(&buf[..n.min(available)]);
        if n > available && fail_if_exceeded {
            return Err(format!(
                "Python output exceeded the {} MiB limit",
                limit / (1024 * 1024)
            ));
        }
    }
    Ok(output)
}

pub async fn run(code: &str, text: &str) -> Result<String, String> {
    let _permit = PYTHON_SEM
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| "Python processing is unavailable".to_string())?;
    let python = tokio::task::spawn_blocking(crate::python_embed::script_python_exe)
        .await
        .map_err(|e| format!("Python setup failed: {e}"))??;
    let input = serde_json::to_vec(&serde_json::json!({"text": text, "code": code}))
        .map_err(|e| format!("Python input encoding failed: {e}"))?;
    let mut command = tokio::process::Command::new(&python);
    command
        .arg("-X")
        .arg("utf8")
        .arg("-u")
        .arg("-c")
        .arg(RUNNER)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start Python ({}): {e}", python.display()))?;
    let _process_tree = ProcessTree::attach(&child)?;
    let mut stdin = child.stdin.take().ok_or("Python stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("Python stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("Python stderr unavailable")?;
    let completed = tokio::time::timeout(TIMEOUT, async {
        let write = async move {
            stdin
                .write_all(&input)
                .await
                .map_err(|e| format!("Python input failed: {e}"))?;
            stdin
                .shutdown()
                .await
                .map_err(|e| format!("Python input close failed: {e}"))?;
            // Closing the actual pipe handle is necessary for json.load() to
            // observe EOF on Windows; shutdown alone is not sufficient.
            drop(stdin);
            Ok::<(), String>(())
        };
        let wait = async {
            child
                .wait()
                .await
                .map_err(|e| format!("Python wait failed: {e}"))
        };
        tokio::try_join!(
            write,
            read_limited(stdout, MAX_STDOUT, true),
            read_limited(stderr, MAX_STDERR, false),
            wait
        )
    })
    .await;
    let (_, stdout, stderr, status) = match completed {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            let _ = child.kill().await;
            return Err(error);
        }
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!(
                "Python timed out after {} seconds",
                TIMEOUT.as_secs()
            ));
        }
    };
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr);
        let tail: String = message
            .chars()
            .rev()
            .take(2000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("Python failed ({}): {}", status, tail.trim()));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}
