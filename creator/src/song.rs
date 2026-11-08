//! Playing a song in the app, for the Emote Maker, through Windows' own media player (MCI in winmm.dll): no audio library to add,
//! and it plays what Windows plays (MP3 and WAV always; M4A, Ogg and FLAC with the codecs the PC has). The song is written to a
//! temporary file for the player and removed when it closes.

use std::path::PathBuf;

pub struct Song {
    path: PathBuf,
    alias: String,
    /// Milliseconds, as the player reports it.
    pub length_ms: u32,
}

#[cfg(windows)]
mod mci {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn mciSendStringW(command: *const u16, ret: *mut u16, ret_len: u32, callback: *mut core::ffi::c_void) -> u32;
        fn mciGetErrorStringW(error: u32, text: *mut u16, len: u32) -> i32;
    }

    /// Sends one MCI command; its answer, or the player's own words for what went wrong.
    pub fn send(command: &str) -> Result<String, String> {
        let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        let mut out = [0u16; 256];
        // SAFETY: both buffers live for the call; the lengths are the buffers' own.
        let code = unsafe { mciSendStringW(wide.as_ptr(), out.as_mut_ptr(), out.len() as u32, std::ptr::null_mut()) };
        let text = |buf: &[u16]| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
        if code == 0 {
            return Ok(text(&out));
        }
        let mut err = [0u16; 256];
        // SAFETY: as above.
        unsafe { mciGetErrorStringW(code, err.as_mut_ptr(), err.len() as u32) };
        Err(text(&err))
    }
}

#[cfg(not(windows))]
mod mci {
    pub fn send(_: &str) -> Result<String, String> {
        Err("Playing a song in the app needs Windows for now.".into())
    }
}

impl Song {
    /// Opens a song (`ext` is its kind: mp3, wav, ...) for playing.
    pub fn open(ext: &str, data: &[u8]) -> Result<Song, String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ext: String = ext.chars().filter(|c| c.is_ascii_alphanumeric()).take(5).collect();
        let path = std::env::temp_dir().join(format!("retrora-song-{}-{n}.{ext}", std::process::id()));
        std::fs::write(&path, data).map_err(|e| format!("Could not ready the song: {e}"))?;
        let alias = format!("retrora_song_{}_{n}", std::process::id());
        // `mpegvideo` is Windows' general player (MP3, WAV, and whatever its codecs read).
        if let Err(e) = mci::send(&format!("open \"{}\" type mpegvideo alias {alias}", path.display())) {
            let _ = std::fs::remove_file(&path);
            return Err(format!("Windows could not open that song ({e}). MP3 and WAV always play; M4A, Ogg and FLAC need their codecs."));
        }
        // From here the song closes and removes its file on any error, by dropping.
        let mut song = Song { path, alias, length_ms: 0 };
        mci::send(&format!("set {} time format milliseconds", song.alias))?;
        song.length_ms = mci::send(&format!("status {} length", song.alias))?.trim().parse().unwrap_or(0);
        Ok(song)
    }

    /// Plays from `seconds` in.
    pub fn play_from(&self, seconds: f32) -> Result<(), String> {
        let ms = ((seconds.max(0.0) * 1000.0) as u32).min(self.length_ms.saturating_sub(1));
        mci::send(&format!("play {} from {ms}", self.alias)).map(|_| ())
    }

    pub fn pause(&self) {
        let _ = mci::send(&format!("stop {}", self.alias));
    }

    pub fn seconds(&self) -> f32 {
        self.length_ms as f32 / 1000.0
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        let _ = mci::send(&format!("close {}", self.alias));
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A WAV of `seconds` of silence (16-bit mono, 8 kHz).
    fn silence(seconds: u32) -> Vec<u8> {
        let samples = 8000 * seconds;
        let data = samples * 2;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data.to_le_bytes());
        out.resize(out.len() + data as usize, 0);
        out
    }

    #[test]
    fn windows_opens_a_song_knows_its_length_and_cleans_up() {
        let song = Song::open("wav", &silence(2)).expect("Windows' player opens a WAV");
        assert!((1900..=2100).contains(&song.length_ms), "{}", song.length_ms);
        // Play from half a second in, and the player says it is playing; paused, it says so.
        song.play_from(0.5).unwrap();
        let mode = mci::send(&format!("status {} mode", song.alias)).unwrap();
        assert_eq!(mode.trim(), "playing", "{mode}");
        song.pause();
        let mode = mci::send(&format!("status {} mode", song.alias)).unwrap();
        assert_eq!(mode.trim(), "stopped", "{mode}");
        let path = song.path.clone();
        assert!(path.exists());
        drop(song);
        assert!(!path.exists(), "the temporary file goes with it");
        assert!(Song::open("mp3", b"not a song").is_err(), "garbage is refused with the player's reason");
    }
}
