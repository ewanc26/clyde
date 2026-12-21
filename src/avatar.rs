//! Avatar algorithm: the image is derived from the bot account's DID and
//! lower-cased handle, so the same account always gets the same picture.

use crate::noise::{generate_noise_pixels, hash32};

/// The account details an avatar is derived from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarAccount {
    pub did: String,
    pub handle: String,
}

/// Seed string. The prefix keeps these images distinct from other noise images
/// built from the same account. It must not change: it is part of the seed, so
/// changing it changes every avatar the bot has already set.
pub fn avatar_seed(account: &AvatarAccount) -> String {
    format!(
        "colibri-bot|avatar|{}|{}",
        account.did,
        account.handle.to_lowercase()
    )
}

/// Grid size (3 to 7) and octaves (2 or 3), derived from the seed.
pub fn avatar_shape(seed: &str) -> (usize, usize) {
    let h = hash32(&format!("{seed}|shape"));
    (3 + (h % 5) as usize, 2 + ((h >> 8) % 2) as usize)
}

/// Renders the avatar as `size` x `size` RGBA pixels.
pub fn render_avatar(account: &AvatarAccount, size: usize) -> Vec<u8> {
    let seed = avatar_seed(account);
    let (grid_size, octaves) = avatar_shape(&seed);
    generate_noise_pixels(size, size, &seed, grid_size, octaves)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_prefix_is_pinned_so_avatars_do_not_change() {
        let account = AvatarAccount {
            did: "did:plc:x".into(),
            handle: "Bot.Example".into(),
        };
        assert_eq!(
            avatar_seed(&account),
            "colibri-bot|avatar|did:plc:x|bot.example"
        );
    }
}
