//! Describes the kinds of content a model accepts and produces.

bitflags! {
    /// Content modalities supported by a model.
    ///
    /// Each bit represents one modality + direction capability so the full set
    /// fits in a single `u8`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[repr(transparent)]
    pub struct Modality: u8 {
        /// Text input capability.
        const TEXT_INPUT = 1 << 0;
        /// Text output capability.
        const TEXT_OUTPUT = 1 << 1;
        /// Image input capability.
        const IMAGE_INPUT = 1 << 2;
        /// Image output capability.
        const IMAGE_OUTPUT = 1 << 3;
        /// Audio input capability.
        const AUDIO_INPUT = 1 << 4;
        /// Audio output capability.
        const AUDIO_OUTPUT = 1 << 5;
        /// Video input capability.
        const VIDEO_INPUT = 1 << 6;
        /// Video output capability.
        const VIDEO_OUTPUT = 1 << 7;

        /// Text input and output capability.
        const TEXT = Self::TEXT_INPUT.bits() | Self::TEXT_OUTPUT.bits();
        /// Image input and output capability.
        const IMAGE = Self::IMAGE_INPUT.bits() | Self::IMAGE_OUTPUT.bits();
        /// Audio input and output capability.
        const AUDIO = Self::AUDIO_INPUT.bits() | Self::AUDIO_OUTPUT.bits();
        /// Video input and output capability.
        const VIDEO = Self::VIDEO_INPUT.bits() | Self::VIDEO_OUTPUT.bits();
    }
}

use bitflags::bitflags;

impl Modality {
    /// Parses a label for both input and output capabilities.
    ///
    /// # Arguments
    ///
    /// - `label`: one of `"text"`, `"image"`, `"audio"` or `"video"`.
    ///
    /// # Returns
    ///
    /// Both flags for the label, or [`None`] for any other string.
    ///
    /// # Remarks
    ///
    /// When adding a new combined flag to the `bitflags!` block above,
    /// add the corresponding label here and to the test below.
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "text" => Some(Self::TEXT),
            "image" => Some(Self::IMAGE),
            "audio" => Some(Self::AUDIO),
            "video" => Some(Self::VIDEO),
            _ => None,
        }
    }
}

impl Default for Modality {
    #[inline]
    fn default() -> Self {
        Self::TEXT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_label_covers_all_combined_flags() {
        // When adding a new combined flag, add its (label, flag) pair here.
        const PAIRS: &[(&str, Modality)] = &[
            ("text", Modality::TEXT),
            ("image", Modality::IMAGE),
            ("audio", Modality::AUDIO),
            ("video", Modality::VIDEO),
        ];
        for (label, expected) in PAIRS {
            assert_eq!(Modality::from_label(label), Some(*expected));
        }

        assert_eq!(Modality::from_label("smell"), None);
    }
}
