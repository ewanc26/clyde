/**
 * Settings read from environment variables. Credentials come only from the
 * environment and are never written to disk by this package.
 */
export interface Config {
	/** Bot account handle or DID, used to sign in to Colibri. */
	botIdentifier: string;
	/** Bot account app password. Never logged. */
	botPassword: string;
	/** DID of the Colibri space to manage. */
	spaceDid: string;
	/** Bluesky list of listed: a `bsky.app` list URL or an `at://` list URI. */
	listedList: string;
	/** Name of the role to grant. Matched exactly against the space's roles. */
	roleName: string;
	/** Invite link used once to join the space, if the bot is not a member yet. */
	inviteUrl: string | undefined;
	/** Where the Colibri session is kept between runs. */
	sessionFile: string;
	/** Minutes between full reconciliations, which catch joins missed while offline. */
	reconcileMinutes: number;
	/** Optional overrides for sandboxes such as Atmosphere in a Box. */
	plcUrl: string | undefined;
	appView: string | undefined;
	pdsUrl: string | undefined;
}

const DID_PATTERN = /^did:[a-z]+:[A-Za-z0-9._:%-]+$/;

function required(env: NodeJS.ProcessEnv, name: string): string {
	const value = env[name]?.trim();
	if (!value) throw new Error(`Missing required environment variable ${name}`);
	return value;
}

function optional(env: NodeJS.ProcessEnv, name: string): string | undefined {
	const value = env[name]?.trim();
	return value ? value : undefined;
}

export function parseConfig(env: NodeJS.ProcessEnv): Config {
	const spaceDid = required(env, 'COLIBRI_BOT_SPACE_DID');
	if (!DID_PATTERN.test(spaceDid)) {
		throw new Error(`COLIBRI_BOT_SPACE_DID must be a DID, got "${spaceDid}"`);
	}

	const minutesRaw = optional(env, 'COLIBRI_BOT_RECONCILE_MINUTES') ?? '15';
	const reconcileMinutes = Number(minutesRaw);
	if (!Number.isFinite(reconcileMinutes) || reconcileMinutes < 1) {
		throw new Error(`COLIBRI_BOT_RECONCILE_MINUTES must be at least 1, got "${minutesRaw}"`);
	}

	return {
		botIdentifier: required(env, 'COLIBRI_BOT_BOT_HANDLE'),
		botPassword: required(env, 'COLIBRI_BOT_BOT_PASSWORD'),
		spaceDid,
		listedList: required(env, 'COLIBRI_BOT_LIST'),
		roleName: optional(env, 'COLIBRI_BOT_ROLE_NAME') ?? 'Supporter',
		inviteUrl: optional(env, 'COLIBRI_BOT_INVITE'),
		sessionFile: optional(env, 'COLIBRI_BOT_SESSION_FILE') ?? '.colibri-bot.json',
		reconcileMinutes,
		plcUrl: optional(env, 'COLIBRI_BOT_PLC_URL'),
		appView: optional(env, 'COLIBRI_BOT_APPVIEW'),
		pdsUrl: optional(env, 'COLIBRI_BOT_PDS_URL'),
	};
}
