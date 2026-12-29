import { z } from 'zod';
import { defineEvent } from '@chainflip/processor/event';

export const webAuthnRelyingPartyUpdated = z.null();

export const webAuthnRelyingPartyUpdatedEvent = defineEvent(
  'WebAuthn.RelyingPartyUpdated',
  webAuthnRelyingPartyUpdated,
);
