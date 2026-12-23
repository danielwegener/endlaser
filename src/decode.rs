//! Decodes a song file (MP3, WAV, FLAC, M4A/AAC, OGG) to mono samples.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, anyhow};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

pub fn decode_mono(path: &Path) -> anyhow::Result<DecodedAudio> {
    let file = File::open(path).with_context(|| format!("{} lässt sich nicht öffnen", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .context("Dateiformat nicht erkannt")?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| anyhow!("keine Tonspur gefunden"))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("Tonspur ohne Codec-Angaben"))?;
    let mut decoder =
        symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let track_id = track.id;

    let mut mono = Vec::new();
    let mut sample_rate = 0;
    let mut interleaved: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                sample_rate = buf.spec().rate();
                let channels = buf.spec().channels().count().max(1);
                interleaved.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut interleaved);
                mono.extend(interleaved.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
            }
            Err(Error::DecodeError(_)) => {} // skip a damaged packet
            Err(e) => return Err(e.into()),
        }
    }
    if sample_rate == 0 {
        return Err(anyhow!("keine Audiodaten dekodiert"));
    }
    Ok(DecodedAudio { samples: mono, sample_rate })
}
