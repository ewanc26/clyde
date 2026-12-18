import { encodePng } from './png.js';
import { renderAvatar, type AvatarAccount } from './algorithm.js';
import { lookupAccount } from './command.js';

interface Session {
	accessJwt: string;
	did: string;
	pds: string;
}

/** Finds the account's PDS from its DID document on the PLC directory. */
async function pdsFor(did: string, fetchFn: typeof fetch): Promise<string> {
	const res = await fetchFn(`https://plc.directory/${did}`);
	if (!res.ok) throw new Error(`Could not read the DID document for ${did} (HTTP ${res.status})`);
	const doc = (await res.json()) as { service?: Array<{ type: string; serviceEndpoint: string }> };
	const pds = doc.service?.find((s) => s.type === 'AtprotoPersonalDataServer')?.serviceEndpoint;
	if (!pds) throw new Error(`No PDS listed for ${did}`);
	return pds;
}

async function login(identifier: string, password: string, fetchFn: typeof fetch): Promise<Session> {
	const did = identifier.startsWith('did:') ? identifier : (await lookupAccount(identifier, fetchFn)).did;
	const pds = await pdsFor(did, fetchFn);
	const res = await fetchFn(`${pds}/xrpc/com.atproto.server.createSession`, {
		method: 'POST',
		headers: { 'content-type': 'application/json' },
		body: JSON.stringify({ identifier: did, password }),
	});
	const body = (await res.json()) as { accessJwt?: string; did?: string; error?: string };
	if (!res.ok || !body.accessJwt || !body.did) {
		throw new Error(`Sign-in failed (${body.error ?? `HTTP ${res.status}`})`);
	}
	return { accessJwt: body.accessJwt, did: body.did, pds };
}

async function xrpc<T>(
	session: Session,
	method: 'GET' | 'POST',
	nsid: string,
	fetchFn: typeof fetch,
	init: { query?: Record<string, string>; body?: BodyInit; contentType?: string } = {},
): Promise<T> {
	const url = new URL(`${session.pds}/xrpc/${nsid}`);
	for (const [k, v] of Object.entries(init.query ?? {})) url.searchParams.set(k, v);
	const headers: Record<string, string> = { authorization: `Bearer ${session.accessJwt}` };
	if (init.contentType) headers['content-type'] = init.contentType;
	const res = await fetchFn(url, { method, headers, body: init.body });
	const text = await res.text();
	const parsed = text ? (JSON.parse(text) as T & { error?: string; message?: string }) : ({} as T);
	if (!res.ok) {
		const reason = (parsed as { error?: string }).error ?? `HTTP ${res.status}`;
		throw new Error(`${nsid} failed: ${reason}`);
	}
	return parsed;
}

/**
 * Renders the account's avatar and sets it as the profile picture. The rest of
 * the profile record (name, description, banner) is kept as it is.
 */
export async function setAvatar(
	identifier: string,
	password: string,
	fetchFn: typeof fetch = fetch,
): Promise<{ account: AvatarAccount; cid: string }> {
	const session = await login(identifier, password, fetchFn);
	const account: AvatarAccount = { did: session.did, handle: (await lookupAccount(session.did, fetchFn)).handle };

	const image = renderAvatar(account);
	const png = encodePng(image.width, image.height, image.rgba);

	const blob = await xrpc<{ blob: unknown }>(session, 'POST', 'com.atproto.repo.uploadBlob', fetchFn, {
		body: new Uint8Array(png),
		contentType: 'image/png',
	});

	let existing: Record<string, unknown> = {};
	try {
		const current = await xrpc<{ value: Record<string, unknown> }>(session, 'GET', 'com.atproto.repo.getRecord', fetchFn, {
			query: { repo: session.did, collection: 'app.bsky.actor.profile', rkey: 'self' },
		});
		existing = current.value ?? {};
	} catch {
		// No profile record yet: start from an empty one.
	}

	await xrpc(session, 'POST', 'com.atproto.repo.putRecord', fetchFn, {
		body: JSON.stringify({
			repo: session.did,
			collection: 'app.bsky.actor.profile',
			rkey: 'self',
			record: { ...existing, $type: 'app.bsky.actor.profile', avatar: blob.blob },
		}),
		contentType: 'application/json',
	});

	const cid = (blob.blob as { ref?: { $link?: string } }).ref?.$link ?? 'unknown';
	return { account, cid };
}

export async function setAvatarFromEnv(env: NodeJS.ProcessEnv): Promise<void> {
	const identifier = env.COLIBRI_BOT_HANDLE?.trim();
	const password = env.COLIBRI_BOT_PASSWORD?.trim();
	if (!identifier || !password) throw new Error('Set COLIBRI_BOT_HANDLE and COLIBRI_BOT_PASSWORD');
	const { account, cid } = await setAvatar(identifier, password);
	console.log(`[colibri-bot] set avatar for ${account.handle} (blob ${cid})`);
}

