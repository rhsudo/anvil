// A button that calls Anvil shows that it was pressed, on a phone, in WebKit, the engine an iPhone uses. The tests are press.ts's.
import { devices } from '@playwright/test';
import { test } from './anvil.ts';
import { pressTests } from './press.ts';

test.use({ ...devices['iPhone 15'] });

pressTests();
