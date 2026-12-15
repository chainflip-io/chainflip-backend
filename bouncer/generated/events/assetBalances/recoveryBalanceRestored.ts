import { z } from 'zod';
import {
  cfChainsAddressForeignChainAddress,
  cfPrimitivesChainsAssetsAnyAsset,
  numberOrHex,
  palletCfAssetBalancesRecoveryRecoveryReference,
  palletCfAssetBalancesRecoveryRecoverySource,
} from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const assetBalancesRecoveryBalanceRestored = z.object({
  asset: cfPrimitivesChainsAssetsAnyAsset,
  amount: numberOrHex,
  destination: cfChainsAddressForeignChainAddress,
  source: palletCfAssetBalancesRecoveryRecoverySource,
  reference: palletCfAssetBalancesRecoveryRecoveryReference,
});

export const assetBalancesRecoveryBalanceRestoredEvent = defineEvent(
  'AssetBalances.RecoveryBalanceRestored',
  assetBalancesRecoveryBalanceRestored,
);
