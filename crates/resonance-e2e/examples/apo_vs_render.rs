//! Windows-only diagnostic: run the APO engine (the exact object audiodg calls) on a
//! stimulus and compare with the offline render of the same exported chain.
#[cfg(windows)]
mod imp {
    use anyhow::{Context, Result};
    use resonance_e2e::render::{load_exported_chain, render};
    use resonance_e2e::stimulus::generate;
    use std::path::PathBuf;

    #[expect(
        unsafe_code,
        reason = "drives the C ABI exactly as the C++ shell in audiodg does"
    )]
    mod apo {
        extern crate resonance_apo;

        unsafe extern "C" {
            fn resonance_apo_create() -> *mut core::ffi::c_void;
            fn resonance_apo_lock(
                p: *mut core::ffi::c_void,
                channels: u32,
                rate: f64,
                max_frames: u32,
            );
            fn resonance_apo_process(
                p: *mut core::ffi::c_void,
                buf: *mut f32,
                frames: u32,
                channels: u32,
            );
        }

        /// Run interleaved stereo `samples` through a fresh engine in `block`-frame buffers,
        /// `wait` after the format lock.
        pub(super) fn process(samples: &mut [f32], block: usize, wait: std::time::Duration) {
            // SAFETY: the engine pointer comes from `create` and is used on this thread only (the
            // exports accept null, so a failed create is harmless), and every buffer is a live
            // slice of `len / 2` stereo frames. The engine is left to the exiting process.
            unsafe {
                let p = resonance_apo_create();
                resonance_apo_lock(p, 2, 48_000.0, block as u32);
                std::thread::sleep(wait);
                for b in samples.chunks_mut(block * 2) {
                    resonance_apo_process(p, b.as_mut_ptr(), (b.len() / 2) as u32, 2);
                }
            }
        }
    }

    pub(super) fn main() -> Result<()> {
        let chain = PathBuf::from(
            std::env::args()
                .nth(1)
                .context("usage: apo_vs_render <chain.bin> [block] [wait ms]")?,
        );
        let block: usize = std::env::args()
            .nth(2)
            .map_or(Ok(480), |s| s.parse())
            .context("block")?;
        let state = resonance_apo::state::default_state_path();
        std::fs::copy(&chain, &state)?;
        std::fs::copy(
            resonance_apo::state::ir_path_for(&chain),
            resonance_apo::state::ir_path_for(&state),
        )
        .ok();
        let stim = generate(48_000, 2, 3.0);
        let (mut c, _) = load_exported_chain(&chain, 2, 48_000.0)?;
        let rb: usize = std::env::var("RENDER_BLOCK")
            .map_or(Ok(1024), |s| s.parse())
            .context("RENDER_BLOCK")?;
        let expected = render(&mut c, &stim.samples, rb);
        let mut got = stim.samples.clone();
        let wait: u64 = std::env::args()
            .nth(3)
            .map_or(Ok(0), |s| s.parse())
            .context("wait ms")?;
        apo::process(&mut got, block, std::time::Duration::from_millis(wait));
        let (mut e2, mut en, mut dot) = (0f64, 0f64, 0f64);
        for (a, b) in got.iter().zip(&expected) {
            e2 += f64::from(a - b).powi(2);
            en += f64::from(*b).powi(2);
            dot += f64::from(*a) * f64::from(*b);
        }
        println!(
            "block {block}: rel diff {:.3e}, gain {:.4}, equal {}",
            (e2 / en).sqrt(),
            dot / en,
            got == expected
        );
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    imp::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("apo_vs_render runs on Windows only");
}
