use crate::HardwareTelemetry;
use std::io::{self, BufRead};
use std::process::{Child, ExitStatus};
use std::time::Duration;

pub const MAX_FRAME: usize = 256 * 1024;

pub fn read_frame(
    reader: &mut impl BufRead,
    frame: &mut Vec<u8>,
    limit: usize,
) -> io::Result<bool> {
    frame.clear();
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return if frame.is_empty() {
                Ok(false)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let newline = buffer.iter().position(|&byte| byte == b'\n');
        let count = newline.unwrap_or(buffer.len());
        if count > limit.saturating_sub(frame.len()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        frame.extend_from_slice(&buffer[..count]);
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            if frame.last() == Some(&b'\r') {
                frame.pop();
            }
            return Ok(true);
        }
    }
}

pub fn bounded_collections(sample: &HardwareTelemetry) -> bool {
    sample.cpu.core_temps.len() <= 512
        && sample.cpu.core_loads.len() <= 512
        && sample.gpus.len() <= 32
        && sample.gpus.iter().all(|gpu| gpu.fans.len() <= 32)
        && sample.motherboard_temps.len() <= 512
        && sample.system_fans.len() <= 256
        && sample.storage_temps.len() <= 128
        && sample
            .storage_temps
            .iter()
            .all(|disk| disk.temperature_channels.len() <= 32)
}

pub trait Process {
    type Status;
    fn poll_exit(&mut self) -> io::Result<Option<Self::Status>>;
    fn kill(&mut self) -> io::Result<()>;
}

impl Process for Child {
    type Status = ExitStatus;

    fn poll_exit(&mut self) -> io::Result<Option<Self::Status>> {
        self.try_wait()
    }

    fn kill(&mut self) -> io::Result<()> {
        Child::kill(self)
    }
}

pub fn stop_process<P: Process>(
    child: &mut P,
    mut sleep: impl FnMut(Duration),
) -> io::Result<P::Status> {
    const INTERVAL: Duration = Duration::from_millis(25);
    for _ in 0..80 {
        match child.poll_exit() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => sleep(INTERVAL),
            Err(_) => break,
        }
    }
    let kill = child.kill();
    // The process may have exited between the final poll and the kill.
    if let Ok(Some(status)) = child.poll_exit() {
        return Ok(status);
    }
    kill?;
    for _ in 0..20 {
        sleep(INTERVAL);
        if let Some(status) = child.poll_exit()? {
            return Ok(status);
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    #[test]
    fn accepts_boundary_and_rejects_oversize_and_truncation() {
        let mut frame = Vec::new();
        let mut reader = BufReader::with_capacity(2, Cursor::new(b"abc\nxy\r\ntrunc"));
        assert!(read_frame(&mut reader, &mut frame, 3).unwrap());
        assert_eq!(frame, b"abc");
        assert!(read_frame(&mut reader, &mut frame, 3).unwrap());
        assert_eq!(frame, b"xy");
        assert_eq!(
            read_frame(&mut reader, &mut frame, 8).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(!read_frame(&mut reader, &mut frame, 8).unwrap());
        let mut reader = BufReader::with_capacity(2, Cursor::new(b"1234\n"));
        assert_eq!(
            read_frame(&mut reader, &mut frame, 3).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(frame.len() <= 3);
    }

    struct Running {
        deny_termination: bool,
        polls: usize,
    }

    impl Process for Running {
        type Status = ();
        fn poll_exit(&mut self) -> io::Result<Option<()>> {
            self.polls += 1;
            Ok(None)
        }
        fn kill(&mut self) -> io::Result<()> {
            if self.deny_termination {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn stop_bounds_wait_when_kill_is_denied_or_exit_is_unconfirmed() {
        for (deny_termination, error, expected_polls) in [
            (true, io::ErrorKind::PermissionDenied, 81),
            (false, io::ErrorKind::TimedOut, 101),
        ] {
            let mut child = Running {
                deny_termination,
                polls: 0,
            };
            let mut waited = Duration::ZERO;
            assert_eq!(
                stop_process(&mut child, |delay| waited += delay)
                    .unwrap_err()
                    .kind(),
                error
            );
            assert_eq!(child.polls, expected_polls);
            assert!(waited <= Duration::from_millis(2500));
        }
    }
}
