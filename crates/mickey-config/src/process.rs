//! Short-lived CLI queries from desktop windows and plugins.
use std::io::{self, Read, Seek, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Wait for the helper itself. A separately launched host or settings window
/// may outlive it and retain an inherited handle on Windows. Reading a file
/// after the helper exits does not require every descendant to close a pipe.
pub fn query(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<String, String> {
    let mut execute = || -> io::Result<String> {
        let mut stdout = tempfile::tempfile()?;
        let mut stderr = tempfile::tempfile()?;
        let stdin = if let Some(input) = input {
            let mut file = tempfile::tempfile()?;
            file.write_all(input)?;
            file.rewind()?;
            Stdio::from(file)
        } else {
            Stdio::null()
        };
        let mut child = command
            .stdin(stdin)
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                // Give the UI its timeout even if a driver delays process teardown.
                let _ = child.kill();
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("No response within {} seconds", timeout.as_secs()),
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let file = if status.success() {
            &mut stdout
        } else {
            &mut stderr
        };
        file.rewind()?;
        let mut bytes = Vec::new();
        file.take(file.metadata()?.len()).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes).trim().to_owned();
        if status.success() {
            Ok(text)
        } else if text.is_empty() {
            Err(io::Error::other(status.to_string()))
        } else {
            Err(io::Error::other(text))
        }
    };
    execute().map_err(|e| e.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn returns_while_a_descendant_still_has_the_output_handle() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("alive");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("sleep 3 & echo $! > \"$1\"; echo launched")
            .arg("sh")
            .arg(&marker);
        let start = Instant::now();
        assert_eq!(
            query(&mut cmd, None, Duration::from_secs(1)).unwrap(),
            "launched"
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        let pid = std::fs::read_to_string(marker).unwrap();
        let _ = Command::new("kill").arg(pid.trim()).status();
    }

    #[test]
    fn a_stalled_helper_times_out_and_normal_queries_keep_their_input_and_errors() {
        assert!(
            query(
                Command::new("sleep").arg("5"),
                None,
                Duration::from_millis(150)
            )
            .unwrap_err()
            .contains("No response")
        );
        assert_eq!(
            query(
                &mut Command::new("cat"),
                Some(b"two PCs"),
                Duration::from_secs(2)
            )
            .unwrap(),
            "two PCs"
        );
        let mut bad = Command::new("sh");
        bad.args(["-c", "echo failure >&2; exit 1"]);
        assert_eq!(
            query(&mut bad, None, Duration::from_secs(2)).unwrap_err(),
            "failure"
        );
    }
}
