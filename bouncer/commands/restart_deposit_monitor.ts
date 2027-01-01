#!/usr/bin/env -S pnpm tsx
// INSTRUCTIONS
// Starts (or restarts) the Deposit Monitor against a running localnet.
// Useful after a runtime upgrade, so that it decodes the updated runtime metadata.
//
// Args:
// --localnet_init <path>: Path to the localnet init directory. Defaults to ./localnet/init.
//
// Example:
// ./commands/restart_deposit_monitor.ts --localnet_init ./../localnet/init

import yargs from 'yargs';
import { hideBin } from 'yargs/helpers';
import { restartDepositMonitor } from 'shared/upgrade_network';
import { runWithTimeoutAndExit } from 'shared/utils';

async function main(): Promise<void> {
  const argv = await yargs(hideBin(process.argv))
    .option('localnet_init', {
      describe: 'Path to the localnet init directory',
      type: 'string',
      default: './localnet/init',
    })
    .help().argv;

  await restartDepositMonitor(argv.localnet_init);
}

await runWithTimeoutAndExit(main(), 5 * 60);
