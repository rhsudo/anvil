// Anvil's design system: the desktop's controls, and the phone's (mobile/). Import a component, or the shared class strings, from one place:
//
//   import { Button, QueueTable, badge } from '@anvil/design-system';
//
// The host must load the theme once (`@anvil/design-system/theme.css`) after its own Anvil tokens, so the desktop
// measurements and status aliases exist. Components use Tailwind v4 utilities only; no component <style> blocks.

export { default as AppShell } from './components/AppShell.svelte';
export { default as BarChart } from './components/BarChart.svelte';
export { default as LineChart } from './components/LineChart.svelte';
export { default as Banner } from './components/Banner.svelte';
export { default as Brand } from './components/Brand.svelte';
export { default as Badge } from './components/Badge.svelte';
export { default as Button } from './components/Button.svelte';
export { default as Checkbox } from './components/Checkbox.svelte';
export { default as CheckboxField } from './components/CheckboxField.svelte';
export { default as CommandPalette } from './components/CommandPalette.svelte';
export { default as Donut } from './components/Donut.svelte';
export { default as EmptyState } from './components/EmptyState.svelte';
export { default as Field } from './components/Field.svelte';
export { default as ChartChooser } from './components/ChartChooser.svelte';
export { default as ChartTip } from './components/ChartTip.svelte';
export { default as Heatmap } from './components/Heatmap.svelte';
export { default as FilterChips } from './components/FilterChips.svelte';
export { default as Icon } from './components/Icon.svelte';
export { default as IconButton } from './components/IconButton.svelte';
export { default as Inspector } from './components/Inspector.svelte';
export { default as Kbd } from './components/Kbd.svelte';
export { default as KeyValue } from './components/KeyValue.svelte';
export { default as Menu } from './components/Menu.svelte';
export { default as SplitButton } from './components/SplitButton.svelte';
export { default as OverviewLanes } from './components/OverviewLanes.svelte';
export { default as PaneTitle } from './components/PaneTitle.svelte';
export { default as CopyButton } from './components/CopyButton.svelte';
export { default as Copyable } from './components/Copyable.svelte';
export { default as PanelSection } from './components/PanelSection.svelte';
export { default as PRHeader } from './components/PRHeader.svelte';
export { default as ProgressBar } from './components/ProgressBar.svelte';
export { default as Skeleton } from './components/Skeleton.svelte';
export { default as Spinner } from './components/Spinner.svelte';
export { default as PRTabs } from './components/PRTabs.svelte';
export { default as QueueTable } from './components/QueueTable.svelte';
export { default as QueueList } from './components/QueueList.svelte';
export { default as SearchField } from './components/SearchField.svelte';
export { default as SegmentedControl } from './components/SegmentedControl.svelte';
export { default as SelectField } from './components/SelectField.svelte';
export { default as SettingsForm } from './components/SettingsForm.svelte';
export { default as Sparkline } from './components/Sparkline.svelte';
export { default as StatTile } from './components/StatTile.svelte';
export { default as Sheet } from './components/Sheet.svelte';
export { default as Sidebar } from './components/Sidebar.svelte';
export { default as StatusBar } from './components/StatusBar.svelte';
export { default as TabStrip } from './components/TabStrip.svelte';
export { default as Tag } from './components/Tag.svelte';
export { default as TextArea } from './components/TextArea.svelte';
export { default as TextField } from './components/TextField.svelte';
export { default as Toast } from './components/Toast.svelte';
export { default as Toolbar } from './components/Toolbar.svelte';

// The phone's controls, and their class strings as one group (`phone.btn('primary')`): the desktop has the same names.
export { default as PhoneCard } from './mobile/PhoneCard.svelte';
export { default as PhoneChart } from './mobile/PhoneChart.svelte';
export { default as PhoneComposer } from './mobile/PhoneComposer.svelte';
export { default as PhonePager } from './mobile/PhonePager.svelte';
export { default as PhoneRow } from './mobile/PhoneRow.svelte';
export { default as PhoneSections } from './mobile/PhoneSections.svelte';
export { default as PhoneSelect } from './mobile/PhoneSelect.svelte';
export { default as PhoneSheet } from './mobile/PhoneSheet.svelte';
export { default as PhoneSwitch } from './mobile/PhoneSwitch.svelte';
export { default as PhoneTabBar } from './mobile/PhoneTabBar.svelte';
export { default as PhoneTextField } from './mobile/PhoneTextField.svelte';
export { default as PhoneToast } from './mobile/PhoneToast.svelte';
export { default as PhoneTopBar } from './mobile/PhoneTopBar.svelte';
export * as phone from './mobile/classes.ts';

export * from './charts.ts';
export * from './classes.ts';
export * from './pr.ts';
export * from './press.ts';
export type * from './types.ts';
