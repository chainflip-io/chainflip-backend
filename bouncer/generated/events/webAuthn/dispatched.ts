import { z } from 'zod';
import { accountId, dispatchResult } from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const webAuthnDispatched = z.object({ accountId, result: dispatchResult });

export const webAuthnDispatchedEvent = defineEvent('WebAuthn.Dispatched', webAuthnDispatched);
