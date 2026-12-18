#!/usr/bin/env node
/**
 * colibri-bot: keeps a role on a Colibri space in step with a
 * Bluesky list. Runs as a long-lived process: it grants the role when a
 * supporter joins, and reconciles the whole space on a timer to catch joins it
 * missed while offline.
 */
import { ColibriClient, type Member } from '@colibri-social/sdk';
import { FileStore } from '@colibri-social/sdk/file-store';
import { fetchListMemberDids, resolveListUri } from './bluesky/list.js';
import { parseConfig } from './config.js';
import { errorMessage, grantIfListed, reconcileSpace } from './colibri/grant.js';
import { findRoleKey } from './colibri/roles.js';
import { writeAvatarPng } from './avatar/command.js';
import { setAvatarFromEnv } from './avatar/upload.js';

const log = (message: string): void => {
	console.log(`[colibri-bot ${new Date().toISOString()}] ${message}`);
};

async function main(): Promise<void> {
	if (process.argv[2] === 'avatar') {
		const out = process.argv[3] ?? 'avatar.png';
		const identifier = process.env.COLIBRI_BOT_HANDLE?.trim();
		if (!identifier) throw new Error('Set COLIBRI_BOT_HANDLE to the bot account (handle or DID)');
		const account = await writeAvatarPng(identifier, out);
		log(`wrote avatar for ${account.handle} to ${out} (not uploaded)`);
		return;
	}

	if (process.argv[2] === 'set-avatar') {
		await setAvatarFromEnv(process.env);
		return;
	}

	const config = parseConfig(process.env);

	const client = await ColibriClient.login({
		identifier: config.botIdentifier,
		password: config.botPassword,
		store: new FileStore(config.sessionFile),
		service: config.pdsUrl,
		appView: config.appView,
		plc: config.plcUrl,
		// Joins are the only membership change this bot reacts to. Messages are not needed.
		watch: [config.spaceDid],
	});

	const space = client.space(config.spaceDid);

	if (config.inviteUrl) {
		try {
			await client.join(config.inviteUrl);
			log('joined the space with the invite');
		} catch (error) {
			if ((error as { code?: unknown }).code === 'AlreadyMember') {
				log('already a member of the space');
			} else {
				throw error;
			}
		}
	}

	const roleKey = findRoleKey(await space.roles(), config.roleName);
	const listUri = await resolveListUri(config.listedList);

	let listed = new Set<string>();
	const refreshList = async (): Promise<void> => {
		listed = await fetchListMemberDids(listUri);
		log(`listed list has ${listed.size} member(s)`);
	};

	let reconciling = false;
	const reconcile = async (): Promise<void> => {
		if (reconciling) return;
		reconciling = true;
		try {
			await refreshList();
			const result = await reconcileSpace(space, { listed, roleKey, log });
			log(`reconcile: checked ${result.checked}, granted ${result.granted}, failed ${result.failed}`);
		} catch (error) {
			log(`reconcile failed: ${errorMessage(error)}`);
		} finally {
			reconciling = false;
		}
	};

	const unsubscribe = client.on('memberJoin', async (member: Member) => {
		try {
			if (!listed.has(member.did)) {
				await refreshList();
			}
			const outcome = await grantIfListed(member, { listed, roleKey, log });
			if (outcome === 'granted') log(`role applied on join for ${member.did}`);
		} catch (error) {
			log(`could not apply role on join for ${member.did}: ${errorMessage(error)}`);
		}
	});

	await reconcile();
	const timer = setInterval(() => void reconcile(), config.reconcileMinutes * 60_000);
	log(`running; reconciling every ${config.reconcileMinutes} minute(s)`);

	const stop = (): void => {
		clearInterval(timer);
		unsubscribe();
		client.close();
		log('stopped');
		process.exit(0);
	};
	process.on('SIGINT', stop);
	process.on('SIGTERM', stop);
}

main().catch((error: unknown) => {
	console.error(`[colibri-bot] fatal: ${errorMessage(error)}`);
	process.exit(1);
});
