import { z } from 'zod';
import {
  accountId,
  cfPrimitivesChainsAssetsAnyAsset,
  numberOrHex,
  palletCfLendingPoolsFixedPriceCloseOutRepaidLoan,
} from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const lendingPoolsLoanAccountClosedOutAtFixedPrices = z.object({
  borrowerId: accountId,
  prices: z.array(z.tuple([cfPrimitivesChainsAssetsAnyAsset, numberOrHex])),
  loans: z.array(palletCfLendingPoolsFixedPriceCloseOutRepaidLoan),
  collateralDebited: z.array(z.tuple([cfPrimitivesChainsAssetsAnyAsset, numberOrHex])),
  unrecoveredUsd: numberOrHex,
});

export const lendingPoolsLoanAccountClosedOutAtFixedPricesEvent = defineEvent(
  'LendingPools.LoanAccountClosedOutAtFixedPrices',
  lendingPoolsLoanAccountClosedOutAtFixedPrices,
);
