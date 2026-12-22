//! Recording the window to a file.
//!
//! The frame is already a CPU buffer, so a recording is a copy of it taken
//! at a fixed rate and handed to a writer thread. The event loop never
//! encodes anything: it copies the frame it has painted into a channel and
//! goes back to the window.
//!
//! Where `ffmpeg` is on the path the frames are piped into it as raw RGBA
//! and come out as whatever the file name asks for. Where it is not, they
//! are written as a numbered run of PNGs beside the file, which is the
//! same recording in a form anything can assemble later.
//!
//! Compiled only in a demo build.

use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How many frames may wait for the writer before the event loop is made
/// to wait for it. Enough to ride out an encoder hiccup, small enough that
/// a stalled encoder is noticed before it eats memory: at 30 fps this is
/// two seconds of slack.
const QUEUE_DEPTH: usize = 60;

/// What became of the frames.
enum Sink {
    /// `ffmpeg` is encoding them as they arrive.
    Encoder { child: Child, program: String },
    /// A numbered run of PNGs in this directory.
    Frames { dir: PathBuf },
}

pub struct Recorder {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    interval: Duration,
    /// When the next frame is wanted. The window is woken for it the same
    /// way a fading scrollbar wakes it.
    pub due: Instant,
    started: Instant,
    frames: u64,
    encoded_by: Option<String>,
    sender: Option<mpsc::SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<Result<(), String>>>,
}

impl Recorder {
    /// Starts recording a `width` by `height` window at `fps`.
    pub fn start(
        path: PathBuf,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self, Box<dyn Error>> {
        if width == 0 || height == 0 {
            return Err("the window has no frame to record yet".into());
        }
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let sink = open_sink(&path, width, height, fps)?;
        let encoded_by = match &sink {
            Sink::Encoder { program, .. } => Some(program.clone()),
            Sink::Frames { .. } => None,
        };
        let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(QUEUE_DEPTH);
        let writer = std::thread::Builder::new()
            .name("frame-recorder".to_string())
            .spawn(move || write_frames(sink, receiver, width as usize, height as usize))?;

        let now = Instant::now();
        Ok(Recorder {
            path,
            width,
            height,
            fps,
            interval: Duration::from_secs_f64(1.0 / f64::from(fps)),
            due: now,
            started: now,
            frames: 0,
            encoded_by,
            sender: Some(sender),
            writer: Some(writer),
        })
    }

    /// Takes `pixels` as this recording's next frame if one is due, and
    /// says when the following one is.
    ///
    /// The size is the one the recording opened with: a window resized
    /// mid-take is cropped or padded, and the recording carries on,
    /// because a demo that loses its recording to a stray drag has lost
    /// the take.
    pub fn frame_due(&mut self, pixels: &[u8], width: usize, height: usize, now: Instant) {
        if now < self.due {
            return;
        }
        // Behind by more than one frame: a slow paint, or the machine
        // busy elsewhere. The recording carries on from now, and the lost
        // frames stay lost instead of arriving in a burst.
        self.due = (self.due + self.interval).max(now);
        let Some(sender) = &self.sender else { return };
        if sender.send(self.fit(pixels, width, height)).is_ok() {
            self.frames += 1;
        }
    }

    /// The recorded frame, cropped or black-padded from a frame of another
    /// size.
    fn fit(&self, pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
        let target_w = self.width as usize;
        let target_h = self.height as usize;
        if width == target_w && height == target_h && pixels.len() >= target_w * target_h * 4 {
            return pixels[..target_w * target_h * 4].to_vec();
        }
        let mut frame = vec![0_u8; target_w * target_h * 4];
        let rows = height.min(target_h);
        let columns = width.min(target_w);
        for row in 0..rows {
            let from = row * width * 4;
            let to = row * target_w * 4;
            let span = columns * 4;
            if from + span > pixels.len() {
                break;
            }
            frame[to..to + span].copy_from_slice(&pixels[from..from + span]);
        }
        frame
    }

    /// Closes the recording and says what it produced.
    pub fn finish(mut self) -> Result<serde_json::Value, String> {
        // Dropping the sender is what tells the writer the take is over.
        self.sender = None;
        let outcome = match self.writer.take() {
            Some(writer) => writer.join().unwrap_or_else(|_| Err("the writer failed".to_string())),
            None => Ok(()),
        };
        let seconds = self.started.elapsed().as_secs_f64();
        outcome?;
        Ok(serde_json::json!({
            "path": self.path.display().to_string(),
            "frames": self.frames,
            "fps": self.fps,
            "width": self.width,
            "height": self.height,
            "seconds": (seconds * 1000.0).round() / 1000.0,
            "encoded_by": self.encoded_by,
        }))
    }
}

/// Starts `ffmpeg` on the frames, or falls back to writing them out.
fn open_sink(path: &Path, width: u32, height: u32, fps: u32) -> Result<Sink, Box<dyn Error>> {
    const PROGRAM: &str = "ffmpeg";
    let mut command = Command::new(PROGRAM);
    command
        .arg("-hide_banner")
        .args(["-loglevel", "error"])
        .arg("-y")
        .args(["-f", "rawvideo"])
        .args(["-pixel_format", "rgba"])
        .args(["-video_size", &format!("{width}x{height}")])
        .args(["-framerate", &fps.to_string()])
        .args(["-i", "-"]);
    if path.extension().and_then(|extension| extension.to_str()) == Some("gif") {
        // A GIF has 256 colours, and the ones a mail client uses are not
        // the ones a fixed palette would pick; the palette is built from
        // the take itself.
        command.args([
            "-vf",
            "split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer",
        ]);
    } else {
        // H.264 wants even dimensions, and a window is any size at all.
        //
        // A take is a master: it is cut, sped up and re-encoded before
        // anyone sees it, and every one of those passes spends the quality
        // this one leaves. Text at a one-pixel stem shows a soft quantizer
        // long before a photograph does, so the rate factor is well below
        // what the finished file is encoded at. The preset stays fast
        // because the encoder runs beside the window it is recording.
        command
            .args(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p"])
            .args(["-c:v", "libx264"])
            .args(["-preset", "veryfast"])
            .args(["-crf", "14"])
            .args(["-movflags", "+faststart"]);
    }
    let started = command
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn();
    match started {
        Ok(child) => Ok(Sink::Encoder { child, program: PROGRAM.to_string() }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let dir = frames_dir(path);
            std::fs::create_dir_all(&dir)?;
            crate::debug_log!("{}", crate::labels::diagnostics::not_installed_recording_as_png_frames(&PROGRAM, &dir.display()));
            Ok(Sink::Frames { dir })
        }
        Err(error) => Err(error.into()),
    }
}

/// Where the PNG frames go when there is nothing to encode them.
fn frames_dir(path: &Path) -> PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy().to_string());
    let name = name.unwrap_or_else(|| "recording".to_string());
    path.with_file_name(format!("{name}.frames"))
}

/// The writer thread: frames in, file out, until the sender is dropped.
fn write_frames(
    sink: Sink,
    receiver: mpsc::Receiver<Vec<u8>>,
    width: usize,
    height: usize,
) -> Result<(), String> {
    match sink {
        Sink::Encoder { mut child, program } => {
            let mut stdin = child.stdin.take().ok_or("the encoder has no input")?;
            let mut failure = None;
            for frame in receiver {
                if let Err(error) = stdin.write_all(&frame) {
                    failure = Some(format!("{program} stopped taking frames: {error}"));
                    break;
                }
            }
            // Closing the pipe is what makes the encoder write its trailer.
            drop(stdin);
            let status = child.wait().map_err(|error| format!("{program} did not finish: {error}"))?;
            if let Some(failure) = failure {
                return Err(failure);
            }
            if !status.success() {
                return Err(format!("{program} exited with {status}"));
            }
            Ok(())
        }
        Sink::Frames { dir } => {
            for (index, frame) in receiver.iter().enumerate() {
                let path = dir.join(format!("frame-{:06}.png", index + 1));
                crate::gui::draw::write_png(&path, &frame, width as u32, height as u32)
                    .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder(width: u32, height: u32) -> Recorder {
        Recorder {
            path: PathBuf::from("/dev/null"),
            width,
            height,
            fps: 30,
            interval: Duration::from_millis(33),
            due: Instant::now(),
            started: Instant::now(),
            frames: 0,
            encoded_by: None,
            sender: None,
            writer: None,
        }
    }

    #[test]
    fn a_frame_the_size_of_the_take_is_passed_through() {
        let recorder = recorder(2, 2);
        let pixels: Vec<u8> = (0..16).collect();
        assert_eq!(recorder.fit(&pixels, 2, 2), pixels);
    }

    #[test]
    fn a_window_that_grew_mid_take_is_cropped_back_to_the_recorded_size() {
        let recorder = recorder(2, 1);
        // Three pixels across, one row: only the first two are recorded.
        let pixels: Vec<u8> = (0..12).collect();
        assert_eq!(recorder.fit(&pixels, 3, 1), vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_window_that_shrank_mid_take_is_padded_rather_than_ending_it() {
        let recorder = recorder(2, 2);
        // One pixel: it goes top left and the rest of the frame is black.
        let pixels: Vec<u8> = vec![9, 9, 9, 9];
        let frame = recorder.fit(&pixels, 1, 1);
        assert_eq!(frame.len(), 2 * 2 * 4);
        assert_eq!(&frame[..4], [9, 9, 9, 9]);
        assert!(frame[4..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn frames_are_taken_at_the_rate_asked_for_and_a_late_one_does_not_pile_up() {
        let mut recorder = recorder(1, 1);
        let start = recorder.due;
        // No sender, so nothing is queued; what is under test is the beat.
        recorder.frame_due(&[0, 0, 0, 0], 1, 1, start);
        assert_eq!(recorder.due, start + recorder.interval);

        // Nothing painted for a second: the next frame is wanted now.
        // Thirty of them are not owed for the second that went by.
        let late = start + Duration::from_secs(1);
        recorder.frame_due(&[0, 0, 0, 0], 1, 1, late);
        assert_eq!(recorder.due, late);
    }

    #[test]
    fn a_frame_asked_for_early_is_not_taken() {
        let mut recorder = recorder(1, 1);
        let due = recorder.due;
        recorder.frame_due(&[0, 0, 0, 0], 1, 1, due - Duration::from_millis(5));
        assert_eq!(recorder.due, due);
    }

    #[test]
    fn the_frame_directory_sits_beside_the_file_it_stands_in_for() {
        assert_eq!(
            frames_dir(Path::new("/tmp/demo.mp4")),
            PathBuf::from("/tmp/demo.mp4.frames")
        );
    }
}
