import { z } from 'zod';
import {
  cfPrimitivesChainsAssetsAnyAsset,
  numberOrHex,
  palletCfAssetBalancesRecoveryRecoveryReference,
  palletCfAssetBalancesRecoveryRecoverySource,
} from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const assetBalancesInFlightPayoutRecorded = z.object({
  payoutId: z.number(),
  asset: cfPrimitivesChainsAssetsAnyAsset,
  amount: numberOrHex,
  source: palletCfAssetBalancesRecoveryRecoverySource,
  reference: palletCfAssetBalancesRecoveryRecoveryReference,
});

export const assetBalancesInFlightPayoutRecordedEvent = defineEvent(
  'AssetBalances.InFlightPayoutRecorded',
  assetBalancesInFlightPayoutRecorded,
);
