//! Diagnostic: how much does the render's output level move when the input is scaled by
//! `<scale_db>`? (A nonlinear chain, e.g. with Dynamic Boost, amplifies small input gain errors.)
//! usage: `render_sensitivity` <chain.bin> <rate> <channels> <`scale_db`> [render-out.wav]
use anyhow::{Context, Result, bail};
use resonance_e2e::render::{BLOCK_FRAMES, load_exported_chain, render};
use resonance_e2e::stimulus::generate;

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let [_, chain, rate, ch, scale_db, rest @ ..] = a.as_slice() else {
        bail!(
            "usage: render_sensitivity <chain.bin> <rate> <channels> <scale_db> [render-out.wav]"
        );
    };
    let (rate, ch): (u32, usize) = (
        rate.parse().context("rate")?,
        ch.parse().context("channels")?,
    );
    let k = 10f32.powf(scale_db.parse::<f32>().context("scale_db")? / 20.0);
    let stim = generate(rate, ch, 5.0);
    let run = |scale: f32| -> Result<Vec<f32>> {
        let (mut c, _) = load_exported_chain(std::path::Path::new(chain), ch, f64::from(rate))?;
        let input: Vec<f32> = stim.samples.iter().map(|v| v * scale).collect();
        Ok(render(&mut c, &input, BLOCK_FRAMES))
    };
    let (o1, o2) = (run(1.0)?, run(k)?);
    if let Some(path) = rest.first() {
        let spec = hound::WavSpec {
            channels: ch as u16,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec)?;
        for v in &o1 {
            w.write_sample(*v)?;
        }
        w.finalize()?;
    }
    println!(
        "output rms ratio {:+.3} dB for input {:+} dB",
        20.0 * (rms(&o2) / rms(&o1)).log10(),
        scale_db
    );
    Ok(())
}
