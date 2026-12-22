use std::process::Command;
use std::time::Duration;

pub(crate) struct Output {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[cfg(any(windows, test))]
const DRAIN_WINDOW: Duration = Duration::from_millis(250);

#[cfg(any(windows, test))]
#[derive(Default)]
struct Stream {
    data: Vec<u8>,
    truncated: bool,
    closed: bool,
}

#[cfg(any(windows, test))]
impl Stream {
    fn push(&mut self, bytes: &[u8], limit: usize) {
        let count = bytes.len().min(limit.saturating_sub(self.data.len()));
        self.data.extend_from_slice(&bytes[..count]);
        self.truncated |= count < bytes.len();
    }

    fn truncated_at_close(&self) -> bool {
        self.truncated || !self.closed
    }
}

#[cfg(windows)]
pub(crate) fn run(mut command: Command, timeout: Duration, limit: usize) -> Result<Output, String> {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use std::process::Stdio;
    use std::time::Instant;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Pipes::PeekNamedPipe;
    use windows::core::PCWSTR;

    struct Job(HANDLE);
    impl Drop for Job {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    fn drain(pipe: &mut (impl Read + AsRawHandle), stream: &mut Stream, limit: usize) {
        if stream.closed {
            return;
        }
        let mut available = 0;
        let result = unsafe {
            PeekNamedPipe(
                HANDLE(pipe.as_raw_handle()),
                None,
                0,
                None,
                Some(&mut available),
                None,
            )
        };
        if let Err(error) = result {
            stream.closed = true;
            // HRESULT_FROM_WIN32 for a closed writer or a disconnected pipe.
            stream.truncated |=
                !matches!(error.code().0 as u32, 0x8007006D | 0x800700E8 | 0x800700E9);
            return;
        }
        if available != 0 {
            let mut buffer = [0; 8192];
            let count = buffer.len().min(available as usize);
            match pipe.read(&mut buffer[..count]) {
                Ok(0) => stream.closed = true,
                Ok(size) => stream.push(&buffer[..size], limit),
                Err(_) => {
                    stream.closed = true;
                    stream.truncated = true;
                }
            }
        }
    }

    let job = Job(unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|error| format!("Не удалось подготовить ограничение процесса: {error}"))?);
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .map_err(|error| format!("Не удалось установить ограничение процесса: {error}"))?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Не удалось запустить процесс: {error}"))?;
    if let Err(error) = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) } {
        // A short-lived child can finish before association. Its buffered output is still readable.
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            return Err(format!("Не удалось ограничить дочерний процесс: {error}"));
        }
    }
    let mut stdout_pipe = child.stdout.take().ok_or("Нет канала stdout")?;
    let mut stderr_pipe = child.stderr.take().ok_or("Нет канала stderr")?;
    let mut stdout = Stream::default();
    let mut stderr = Stream::default();
    let mut deadline = Instant::now() + timeout;
    let mut result = None;
    loop {
        drain(&mut stdout_pipe, &mut stdout, limit);
        drain(&mut stderr_pipe, &mut stderr, limit);
        if result.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    result = Some((status.code(), false));
                    deadline = Instant::now() + DRAIN_WINDOW;
                }
                Ok(None) if Instant::now() >= deadline => {
                    let _ = unsafe { TerminateJobObject(job.0, 1) };
                    let _ = child.kill();
                    result = Some((None, true));
                    deadline = Instant::now() + DRAIN_WINDOW;
                }
                Err(error) => {
                    let _ = child.kill();
                    return Err(format!("Не удалось дождаться завершения процесса: {error}"));
                }
                Ok(None) => {}
            }
        }
        if let Some((exit_code, timed_out)) = result
            && ((stdout.closed && stderr.closed) || Instant::now() >= deadline)
        {
            return Ok(Output {
                exit_code,
                timed_out,
                stdout_truncated: stdout.truncated_at_close(),
                stderr_truncated: stderr.truncated_at_close(),
                stdout: stdout.data,
                stderr: stderr.data,
            });
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(not(windows))]
pub(crate) fn run(_: Command, _: Duration, _: usize) -> Result<Output, String> {
    Err("Ограниченный запуск доступен только в Windows".into())
}

#[cfg(test)]
#[test]
fn output_cap_and_unclosed_pipe_report_partial_output() {
    let mut stream = Stream::default();
    stream.push(b"abc", 4);
    assert!(stream.truncated_at_close());
    assert!(DRAIN_WINDOW < Duration::from_secs(1));
    stream.closed = true;
    assert!(!stream.truncated_at_close());
    stream.push(b"DEF", 4);
    assert_eq!(stream.data, b"abcD");
    assert!(stream.truncated_at_close());
}
