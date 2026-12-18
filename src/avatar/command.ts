import { writeFile } from 'node:fs/promises';
import { encodePng } from './png.js';
import { renderAvatar, type AvatarAccount } from './algorithm.js';

/** Looks up the DID and handle of an account from its public profile. */
export async function lookupAccount(identifier: string, fetchFn: typeof fetch = fetch): Promise<AvatarAccount> {
	const url = `https://public.api.bsky.app/xrpc/app.bsky.actor.getProfile?actor=${encodeURIComponent(identifier)}`;
	const res = await fetchFn(url, { headers: { accept: 'application/json' } });
	if (!res.ok) throw new Error(`Could not read the profile of ${identifier} (HTTP ${res.status})`);
	const body = (await res.json()) as { did?: unknown; handle?: unknown };
	if (typeof body.did !== 'string' || typeof body.handle !== 'string') {
		throw new Error(`The profile of ${identifier} has no DID or handle`);
	}
	return { did: body.did, handle: body.handle };
}

/** Renders the account's avatar to a PNG file. Makes no changes to the account. */
export async function writeAvatarPng(identifier: string, outPath: string): Promise<AvatarAccount> {
	const account = await lookupAccount(identifier);
	const image = renderAvatar(account);
	await writeFile(outPath, encodePng(image.width, image.height, image.rgba));
	return account;
}
