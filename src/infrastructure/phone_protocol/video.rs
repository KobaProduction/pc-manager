//! Stateful H.264 (Annex B). Encoding and decoding belong on blocking workers.
use openh264::{
    OpenH264API,
    decoder::Decoder,
    encoder::{
        BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode, UsageType,
    },
    formats::{RgbSliceU8, YUVBuffer, YUVSource},
};
use std::io;

pub struct ScreenEncoder(Encoder);
pub struct ScreenDecoder(Decoder);

impl ScreenEncoder {
    /// # Errors
    /// The platform could not allocate the codec.
    pub fn new() -> io::Result<Self> {
        let options = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(3_500_000))
            .max_frame_rate(FrameRate::from_hz(30.))
            .intra_frame_period(IntraFramePeriod::from_num_frames(60))
            .adaptive_quantization(false)
            .background_detection(false)
            .num_threads(1);
        Encoder::with_api_config(OpenH264API::from_source(), options)
            .map(Self)
            .map_err(io::Error::other)
    }
    /// # Errors
    /// Invalid RGB dimensions or a failed encode.
    pub fn encode(
        &mut self,
        pixels: &[u8],
        size: (usize, usize),
        keyframe: bool,
    ) -> io::Result<Vec<u8>> {
        let len = rgb_length(size)?;
        if len != pixels.len() {
            return Err(io::Error::other("invalid desktop stride"));
        }
        if keyframe {
            self.0.force_intra_frame();
        }
        let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(pixels, size));
        self.0
            .encode(&yuv)
            .map(|stream| stream.to_vec())
            .map_err(io::Error::other)
    }
}

pub struct Picture {
    pub rgb: Vec<u8>,
    pub size: [usize; 2],
}
impl ScreenDecoder {
    /// # Errors
    /// The platform could not allocate the decoder.
    pub fn new() -> io::Result<Self> {
        Decoder::new().map(Self).map_err(io::Error::other)
    }
    /// # Errors
    /// Invalid or oversized H.264 access unit.
    pub fn decode(&mut self, bytes: &[u8]) -> io::Result<Option<Picture>> {
        let Some(yuv) = self.0.decode(bytes).map_err(io::Error::other)? else {
            return Ok(None);
        };
        let (w, h) = yuv.dimensions();
        let mut rgb = vec![0; rgb_length((w, h))?];
        yuv.write_rgb8(&mut rgb);
        Ok(Some(Picture { rgb, size: [w, h] }))
    }
}
fn rgb_length((w, h): (usize, usize)) -> io::Result<usize> {
    if [w, h]
        .into_iter()
        .all(|d| (16..=1920).contains(&d) && d.is_multiple_of(2))
    {
        Ok(w * h * 3)
    } else {
        Err(io::Error::other("invalid screen size"))
    }
}
