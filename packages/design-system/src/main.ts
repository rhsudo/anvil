// The storybook's entry: a standalone Vite app, not a route in Anvil. It mounts the gallery with the app's own design
// tokens (packages/web/src/tokens.css) and the package's theme layer, so what is shown here is what a screen gets.
import { mount } from 'svelte';
import './storybook.css';
import Storybook from './Storybook.svelte';

const target = document.getElementById('app');
if (!target) throw new Error('design system: no #app element');

export default mount(Storybook, { target });
