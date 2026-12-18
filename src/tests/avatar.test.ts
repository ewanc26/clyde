import { test } from 'node:test';
import assert from 'node:assert/strict';
import { inflateSync } from 'node:zlib';
import { avatarSeed, avatarShape, renderAvatar } from '../avatar/algorithm.js';
import { encodePng } from '../avatar/png.js';

const ACCOUNT = { did: 'did:plc:examplebot1', handle: 'Bot.Example.Test' };

test('avatarSeed lower-cases the handle and keeps the DID', () => {
	assert.equal(avatarSeed(ACCOUNT), 'colibri-bot|avatar|did:plc:examplebot1|bot.example.test');
});

test('avatarShape stays in range and is stable for a seed', () => {
	const a = avatarShape('seed-one');
	assert.ok(a.gridSize >= 3 && a.gridSize <= 7);
	assert.ok(a.octaves === 2 || a.octaves === 3);
	assert.deepEqual(avatarShape('seed-one'), a);
});

test('renderAvatar is deterministic and changes with the account', () => {
	const first = renderAvatar(ACCOUNT, 32);
	const again = renderAvatar({ ...ACCOUNT }, 32);
	assert.deepEqual(first.rgba, again.rgba);
	const other = renderAvatar({ did: 'did:plc:someoneelse', handle: 'other.example.test' }, 32);
	assert.notDeepEqual(first.rgba, other.rgba);
	assert.equal(first.rgba.length, 32 * 32 * 4);
});

test('encodePng writes a valid PNG whose pixels round-trip through zlib', () => {
	const width = 3;
	const height = 2;
	const rgba = new Uint8ClampedArray(width * height * 4).map((_, i) => (i * 37) & 0xff);
	const png = encodePng(width, height, rgba);

	assert.deepEqual([...png.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
	assert.equal(png.readUInt32BE(16), width);
	assert.equal(png.readUInt32BE(20), height);

	// Locate the IDAT chunk and check its scanlines carry the original pixels.
	let offset = 8;
	let idat: Buffer | undefined;
	while (offset < png.length) {
		const len = png.readUInt32BE(offset);
		const type = png.subarray(offset + 4, offset + 8).toString('ascii');
		if (type === 'IDAT') idat = png.subarray(offset + 8, offset + 8 + len);
		offset += 12 + len;
	}
	assert.ok(idat);
	const raw = inflateSync(idat);
	const stride = width * 4;
	for (let y = 0; y < height; y++) {
		assert.equal(raw[y * (stride + 1)], 0, 'filter byte is 0');
		assert.deepEqual([...raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1))], [...rgba.subarray(y * stride, (y + 1) * stride)]);
	}
});

test('encodePng rejects a buffer of the wrong size', () => {
	assert.throws(() => encodePng(2, 2, new Uint8ClampedArray(5)), /expected 16/);
});
