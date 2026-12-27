//! The colours of Skel's logo, which every interface draws in, and what each means. A shade is
//! `0xRRGGBB`. Those for text have a contrast of at least 4.5 to 1 on the grounds in common use.

/// A colour for a dark ground, for a light one, and where the ground is not known.
pub type Text = [u32; 3];
/// A ground for a dark interface and for a light one.
pub type Ground = [u32; 2];

/// The person, and what runs.
pub const RUST: Text = [0xD2_7F_5C, 0xA1_4F_2C, 0xC2_6D_4A];
/// Done.
pub const MOSS: Text = [0x7F_AF_6A, 0x3C_72_2E, 0x6F_9C_5A];
/// Waits for the person.
pub const OCHRE: Text = [0xD8_B2_43, 0x7D_62_00, 0xB8_92_2A];
/// Failed, or takes a guard away.
pub const BRICK: Text = [0xF2_66_7F, 0xBE_1E_45, 0xD6_47_67];
/// Names and code.
pub const SLATE: Text = [0x6F_A6_CC, 0x2C_6A_96, 0x5B_93_BC];
/// Text that says less.
pub const QUIET: Ground = [0x9C_96_8E, 0x66_61_5A];

pub const ADDED: Ground = [0x20_2A_1A, 0xE4_EE_D9];
pub const ADDED_WORDS: Ground = [0x2F_45_26, 0xCF_E3_BE];
pub const REMOVED: Ground = [0x33_1F_1B, 0xF8_E2_DC];
pub const REMOVED_WORDS: Ground = [0x55_29_1F, 0xF2_CB_C1];
