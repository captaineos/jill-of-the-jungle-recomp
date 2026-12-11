//! Thin native binding to libADLMIDI for Creative Music Format playback.

use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::path::Path;
use std::ptr::NonNull;

/// Interleaved stereo float format from adlmidi.h.
#[repr(C)]
struct AudioFormat {
    sample_type: c_int,
    container_size: c_uint,
    sample_offset: c_uint,
}

const INTERLEAVED_F32: AudioFormat = AudioFormat {
    sample_type: 2, // ADLMIDI_SampleType_F32
    container_size: 4,
    sample_offset: 8,
};

/// Owned native synthesizer valid while the library remains loaded.
struct Decoder {
    /// Pointer returned by `adl_init`.
    player: NonNull<c_void>,
    /// Deallocator from the same library that allocated the player.
    close: unsafe extern "C" fn(*mut c_void),
}

impl Drop for Decoder {
    /// Releases this synthesizer exactly once before unloading the library.
    fn drop(&mut self) {
        // SAFETY: player came from adl_init and is exclusively owned here.
        unsafe { (self.close)(self.player.as_ptr()) };
    }
}

/// Renders a local CMF file to stereo floating point PCM.
pub(super) fn decode(path: &Path, sample_rate: u32, music_step: u32) -> Result<Vec<f32>, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let audio_dir = executable
        .parent()
        .ok_or("missing application directory")?
        .join("audio");
    let name = if cfg!(windows) {
        "libADLMIDI.dll"
    } else if cfg!(target_os = "macos") {
        "libADLMIDI.dylib"
    } else {
        "libADLMIDI.so"
    };
    decode_with_library(path, &audio_dir.join(name), sample_rate, music_step)
}

/// Ep2/Ep3 (v1.0) advance the music only when a check every `step` PIT counts finds a whole music
/// tick due, dropping the remainder; returns the resulting speed (1.0 = the CMF's own rate).
pub(super) fn dos_tempo(track: &[u8], step: u32) -> f64 {
    let tps = track.get(0x0c..0x0e).map_or(0, |b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    if step == 0 || tps == 0 {
        return 1.0;
    }
    let tick = 0x0012_34dc / tps;
    f64::from(tick) / f64::from(tick.div_ceil(step) * step)
}

/// Renders a track using the explicit packaged API library.
pub(super) fn decode_with_library(
    path: &Path,
    library_path: &Path,
    sample_rate: u32,
    music_step: u32,
) -> Result<Vec<f32>, String> {
    let track = std::fs::read(path).map_err(|error| error.to_string())?;
    if !track.starts_with(b"CTMF") {
        return Err("expected a Creative Music Format track".into());
    }
    let size = c_ulong::try_from(track.len()).map_err(|_| "track is too large")?;
    // SAFETY: the application loads its packaged library at an absolute path.
    #[cfg(windows)]
    let library: Library = unsafe {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            Library as WindowsLibrary,
        };
        WindowsLibrary::load_with_flags(
            library_path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|error| error.to_string())?
    .into();
    // SAFETY: the application loads its packaged library at an absolute path.
    #[cfg(not(windows))]
    let library = unsafe { Library::new(library_path) }.map_err(|error| error.to_string())?;

    // SAFETY: these signatures match adlmidi.h. The input stays alive until the
    // player is dropped. The samples buffer holds the full size passed to play.
    unsafe {
        let init = library.get::<unsafe extern "C" fn(c_long) -> *mut c_void>(b"adl_init\0");
        let close = library.get::<unsafe extern "C" fn(*mut c_void)>(b"adl_close\0");
        let open = library
            .get::<unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_int>(
                b"adl_openData\0",
            );
        let error_info =
            library.get::<unsafe extern "C" fn(*mut c_void) -> *const c_char>(b"adl_errorInfo\0");
        let set_loop =
            library.get::<unsafe extern "C" fn(*mut c_void, c_int)>(b"adl_setLoopEnabled\0");
        let set_tempo = library.get::<unsafe extern "C" fn(*mut c_void, f64)>(b"adl_setTempo\0");
        let play = library.get::<unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *mut u8,
            *mut u8,
            *const AudioFormat,
        ) -> c_int>(b"adl_playFormat\0");
        let (init, close, open, error_info, set_loop, play) = (
            init.map_err(|error| error.to_string())?,
            close.map_err(|error| error.to_string())?,
            open.map_err(|error| error.to_string())?,
            error_info.map_err(|error| error.to_string())?,
            set_loop.map_err(|error| error.to_string())?,
            play.map_err(|error| error.to_string())?,
        );
        let decoder = Decoder {
            player: NonNull::new(init(
                c_long::try_from(sample_rate).map_err(|_| "invalid PCM rate")?,
            ))
            .ok_or("could not initialize FM synthesizer")?,
            close: *close,
        };
        let player = decoder.player.as_ptr();
        if open(player, track.as_ptr().cast(), size) != 0 {
            let error = error_info(player);
            return Err(if error.is_null() {
                "FM synthesizer rejected the track".into()
            } else {
                CStr::from_ptr(error).to_string_lossy().into_owned()
            });
        }
        set_loop(player, 0);
        set_tempo.map_err(|error| error.to_string())?(player, dos_tempo(&track, music_step));
        let mut pcm = Vec::new();
        let mut block = [0.0f32; 4096];
        while pcm.len() < sample_rate as usize * 2 * 600 {
            let left = block.as_mut_ptr();
            let count = play(
                player,
                block.len() as c_int,
                left.cast(),
                left.add(1).cast(),
                &INTERLEAVED_F32,
            );
            if count == 0 && !pcm.is_empty() {
                return Ok(pcm);
            }
            if count <= 0 || count as usize > block.len() || count % 2 != 0 {
                return Err("FM synthesizer returned invalid stereo PCM".into());
            }
            pcm.extend_from_slice(&block[..count as usize]);
        }
        Err("FM track exceeded the decoder duration limit".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ep2/Ep3's 3136-count check slows a 96 Hz song by 0.93%; no step keeps the CMF rate.
    #[test]
    fn dos_tempo_quantizes_to_the_check_step() {
        let mut track = vec![0u8; 0x10];
        track[0x0c..0x0e].copy_from_slice(&96u16.to_le_bytes());
        assert!((dos_tempo(&track, 3136) - 12428.0 / 12544.0).abs() < 1e-9);
        assert!((dos_tempo(&track, 7168) - 12428.0 / 14336.0).abs() < 1e-9);
        assert_eq!(dos_tempo(&track, 0), 1.0);
    }

    /// The installed track must decode to audible samples in both stereo channels.
    #[test]
    fn decodes_original_cmf_when_library_and_game_data_are_available() {
        let (Some(data), Some(library)) = (
            std::env::var_os("JILL_DATA_DIR"),
            std::env::var_os("JILL_TEST_CMF_LIBRARY"),
        ) else {
            eprintln!("skipping CMF playback test without game data and libADLMIDI");
            return;
        };
        let directory = jill_data::DataDirectory::new(data);
        let track = directory
            .resolve_path_case_insensitive("FUNKY.DDT")
            .expect("original menu track");
        let rate = 48_000;
        let samples =
            decode_with_library(&track, Path::new(&library), rate, 0).expect("menu track decodes");
        assert!(samples.len() > rate as usize * 2);
        assert!(
            samples
                .chunks_exact(2)
                .any(|frame| frame[0] != 0.0 && frame[1] != 0.0)
        );
    }
}
