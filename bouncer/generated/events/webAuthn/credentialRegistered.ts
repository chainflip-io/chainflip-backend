import { z } from 'zod';
import { accountId, hexString } from '../common';
import { defineEvent } from '@chainflip/processor/event';

export const webAuthnCredentialRegistered = z.object({
  accountId,
  aaguid: hexString,
  sponsor: accountId,
});

export const webAuthnCredentialRegisteredEvent = defineEvent(
  'WebAuthn.CredentialRegistered',
  webAuthnCredentialRegistered,
);
