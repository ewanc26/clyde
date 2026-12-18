import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseConfig } from '../config.js';
import { fetchListMemberDids, parseListInput, resolveListUri, type FetchLike } from '../bluesky/list.js';
import { findRoleKey, rolesAfterGrant } from '../colibri/roles.js';
import { grantIfListed, reconcileSpace, type MemberLike, type SpaceLike } from '../colibri/grant.js';

const SPACE = 'did:plc:examplespace1';
const BASE_ENV = {
	COLIBRI_BOT_BOT_HANDLE: 'bot.example.test',
	COLIBRI_BOT_BOT_PASSWORD: 'not-a-real-password',
	COLIBRI_BOT_SPACE_DID: SPACE,
	COLIBRI_BOT_LIST: 'https://bsky.app/profile/example.test/lists/3kexamplelist1',
};

test('parseConfig reads required values and applies defaults', () => {
	const config = parseConfig(BASE_ENV);
	assert.equal(config.roleName, 'Supporter');
	assert.equal(config.reconcileMinutes, 15);
	assert.equal(config.sessionFile, '.colibri-bot.json');
	assert.equal(config.inviteUrl, undefined);
});

test('parseConfig rejects a missing password and a non-DID space', () => {
	const { COLIBRI_BOT_BOT_PASSWORD: _omit, ...withoutPassword } = BASE_ENV;
	assert.throws(() => parseConfig(withoutPassword), /COLIBRI_BOT_BOT_PASSWORD/);
	assert.throws(() => parseConfig({ ...BASE_ENV, COLIBRI_BOT_SPACE_DID: 'space-name' }), /must be a DID/);
});

test('parseConfig rejects a reconcile interval under one minute', () => {
	assert.throws(() => parseConfig({ ...BASE_ENV, COLIBRI_BOT_RECONCILE_MINUTES: '0' }), /at least 1/);
});

test('parseListInput reads bsky.app URLs and at:// URIs', () => {
	assert.deepEqual(parseListInput(BASE_ENV.COLIBRI_BOT_LIST), {
		actor: 'example.test',
		rkey: '3kexamplelist1',
		needsResolve: true,
	});
	assert.deepEqual(parseListInput('at://did:plc:abc/app.bsky.graph.list/3xyz'), {
		actor: 'did:plc:abc',
		rkey: '3xyz',
		needsResolve: false,
	});
	assert.throws(() => parseListInput('https://example.com/nope'), /Not a Bluesky list/);
});

test('resolveListUri turns a handle-based URL into an at:// list URI', async () => {
	const fake: FetchLike = async (url) => {
		assert.match(String(url), /resolveHandle\?handle=example\.test/);
		return new Response(JSON.stringify({ did: 'did:plc:owner' }), { status: 200 });
	};
	assert.equal(
		await resolveListUri(BASE_ENV.COLIBRI_BOT_LIST, fake),
		'at://did:plc:owner/app.bsky.graph.list/3kexamplelist1',
	);
});

test('fetchListMemberDids follows pagination and collects every subject DID', async () => {
	const pages = [
		{ items: [{ subject: { did: 'did:plc:one' } }], cursor: 'next' },
		{ items: [{ subject: { did: 'did:web:two.example' } }, { subject: {} }] },
	];
	const seenCursors: Array<string | null> = [];
	const fake: FetchLike = async (url) => {
		seenCursors.push(new URL(String(url)).searchParams.get('cursor'));
		return new Response(JSON.stringify(pages[seenCursors.length - 1]), { status: 200 });
	};
	const dids = await fetchListMemberDids('at://did:plc:owner/app.bsky.graph.list/3kexamplelist1', fake);
	assert.deepEqual([...dids].sort(), ['did:plc:one', 'did:web:two.example']);
	assert.deepEqual(seenCursors, [null, 'next']);
});

test('fetchListMemberDids throws on an HTTP error', async () => {
	const fake: FetchLike = async () => new Response('nope', { status: 500 });
	await assert.rejects(fetchListMemberDids('at://did:plc:x/app.bsky.graph.list/1', fake), /HTTP 500/);
});

test('findRoleKey matches the exact name and refuses missing or duplicate names', () => {
	const roles = [
		{ name: 'Members', rkey: '3aaa' },
		{ name: 'Supporter', rkey: '3bbb' },
	];
	assert.equal(findRoleKey(roles, 'Supporter'), '3bbb');
	assert.throws(() => findRoleKey(roles, 'supporter'), /No role named/);
	assert.throws(
		() => findRoleKey([...roles, { name: 'Supporter', rkey: '3ccc' }], 'Supporter'),
		/More than one role/,
	);
});

test('rolesAfterGrant keeps existing roles and returns undefined when already held', () => {
	assert.deepEqual(rolesAfterGrant(['3aaa'], '3bbb'), ['3aaa', '3bbb']);
	assert.equal(rolesAfterGrant(['3aaa', '3bbb'], '3bbb'), undefined);
});

function fakeMember(did: string, roles: string[], failWith?: string) {
	const calls: string[][] = [];
	const member: MemberLike & { calls: string[][] } = {
		did,
		roles,
		calls,
		async setRoles(next: string[]) {
			if (failWith) throw new Error(failWith);
			calls.push(next);
		},
	};
	return member;
}

test('grantIfListed adds the role only for listed who lack it', async () => {
	const logs: string[] = [];
	const ctx = { listed: new Set(['did:plc:yes']), roleKey: '3bbb', log: (m: string) => logs.push(m) };

	const yes = fakeMember('did:plc:yes', ['3aaa']);
	assert.equal(await grantIfListed(yes, ctx), 'granted');
	assert.deepEqual(yes.calls, [['3aaa', '3bbb']]);

	const already = fakeMember('did:plc:yes', ['3bbb']);
	assert.equal(await grantIfListed(already, ctx), 'skipped');
	assert.deepEqual(already.calls, []);

	const stranger = fakeMember('did:plc:no', []);
	assert.equal(await grantIfListed(stranger, ctx), 'skipped');
	assert.deepEqual(stranger.calls, []);
});

test('reconcileSpace walks every page, grants what is missing and keeps going after a failure', async () => {
	const pageOne = [fakeMember('did:plc:a', []), fakeMember('did:plc:b', ['3bbb'])];
	const pageTwo = [fakeMember('did:plc:c', ['3aaa']), fakeMember('did:plc:d', [], 'RoleHierarchy')];
	const requestedCursors: Array<string | undefined> = [];
	const space: SpaceLike = {
		async members(paging) {
			requestedCursors.push(paging?.cursor);
			return paging?.cursor
				? { members: pageTwo, cursor: undefined }
				: { members: pageOne, cursor: 'page2' };
		},
	};
	const logs: string[] = [];
	const result = await reconcileSpace(space, {
		listed: new Set(['did:plc:a', 'did:plc:c', 'did:plc:d']),
		roleKey: '3bbb',
		log: (m) => logs.push(m),
	});

	assert.deepEqual(requestedCursors, [undefined, 'page2']);
	assert.deepEqual(result, { checked: 4, granted: 2, failed: 1 });
	assert.deepEqual(pageOne[0].calls, [['3bbb']]);
	assert.deepEqual(pageTwo[0].calls, [['3aaa', '3bbb']]);
	assert.ok(logs.some((line) => line.includes('did:plc:d') && line.includes('RoleHierarchy')));
});
