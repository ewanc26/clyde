import { generateNoisePixels, hash32 } from '@ewanc26/noise';

/** The account details an avatar is derived from. */
export interface AvatarAccount {
	did: string;
	handle: string;
}

export interface AvatarImage {
	width: number;
	height: number;
	/** 8-bit RGBA pixels, row-major. */
	rgba: Uint8ClampedArray;
}

/**
 * The seed is the DID plus the lower-cased handle. A DID never changes, and the
 * handle changes only when the account is renamed, so the image changes only
 * with the account's identity. The `colibri-bot|avatar` prefix keeps these
 * images distinct from other noise images built from the same account.
 */
export function avatarSeed(account: AvatarAccount): string {
	return `colibri-bot|avatar|${account.did}|${account.handle.toLowerCase()}`;
}

/**
 * Derives the noise shape from the seed. Grid size is 3 to 7, and octaves are
 * 2 or 3, so every account gets a different texture but the same one each time.
 */
export function avatarShape(seed: string): { gridSize: number; octaves: number } {
	const h = hash32(`${seed}|shape`);
	return { gridSize: 3 + (h % 5), octaves: 2 + ((h >>> 8) % 2) };
}

/** Renders the account's avatar as a square of RGBA pixels. Deterministic. */
export function renderAvatar(account: AvatarAccount, size = 400): AvatarImage {
	const seed = avatarSeed(account);
	const { gridSize, octaves } = avatarShape(seed);
	const rgba = generateNoisePixels(size, size, seed, { gridSize, octaves });
	return { width: size, height: size, rgba };
}
