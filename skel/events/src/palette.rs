//! The colours of Skel's logo, which every interface draws in, and what each means. A shade is
//! `0xRRGGBB`. They differ in lightness as well as in hue, so that they do not look alike to
//! someone who takes red for green. Those for text have a contrast of at least 4.5 to 1 on the grounds in common use.

/// A colour for a dark ground, for a light one, and where the ground is not known.
pub type Text = [u32; 3];
/// A ground for a dark interface and for a light one.
pub type Ground = [u32; 2];

/// The person, and what runs.
pub const RUST: Text = [0xF0_8A_5D, 0xB0_44_17, 0xD0_66_3A];
/// Done.
pub const MOSS: Text = [0x8F_D1_9E, 0x15_60_3A, 0x4F_9A_68];
/// Waits for the person.
pub const OCHRE: Text = [0xF2_CC_60, 0x8A_61_00, 0xAE_84_20];
/// Failed, or takes a guard away.
pub const BRICK: Text = [0xF7_65_7C, 0xA8_0F_33, 0xDC_45_60];
/// Names and code.
pub const SLATE: Text = [0x8A_B8_F0, 0x1F_5F_BF, 0x4F_8A_D6];
/// Text that says less.
pub const QUIET: Ground = [0xA3_A3_A8, 0x5C_5C_63];

/// The same on the band behind what the person writes, where the ground is dark.
pub const QUIET_ON_BAND: u32 = 0xB4_B4_B9;

pub const ADDED: Ground = [0x1B_30_24, 0xE0_F3_E6];
pub const ADDED_WORDS: Ground = [0x2A_52_39, 0xBF_E6_CB];
pub const REMOVED: Ground = [0x3A_1D_24, 0xFB_E4_E8];
pub const REMOVED_WORDS: Ground = [0x5E_28_33, 0xF5_C4_CD];
