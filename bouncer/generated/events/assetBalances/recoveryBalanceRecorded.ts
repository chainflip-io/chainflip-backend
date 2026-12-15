import { z } from 'zod';
import { accountId, cfPrimitivesChainsAssetsAnyAsset, numberOrHex } from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const assetBalancesRecoveryBalanceRecorded = z.object({
  accountId,
  asset: cfPrimitivesChainsAssetsAnyAsset,
  amount: numberOrHex,
});

export const assetBalancesRecoveryBalanceRecordedEvent = defineEvent(
  'AssetBalances.RecoveryBalanceRecorded',
  assetBalancesRecoveryBalanceRecorded,
);
