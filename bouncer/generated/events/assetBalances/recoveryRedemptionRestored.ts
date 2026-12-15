import { z } from 'zod';
import { accountId, numberOrHex, palletCfAssetBalancesRecoveryRecoveryReference } from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const assetBalancesRecoveryRedemptionRestored = z.object({
  accountId,
  amount: numberOrHex,
  reference: palletCfAssetBalancesRecoveryRecoveryReference,
});

export const assetBalancesRecoveryRedemptionRestoredEvent = defineEvent(
  'AssetBalances.RecoveryRedemptionRestored',
  assetBalancesRecoveryRedemptionRestored,
);
