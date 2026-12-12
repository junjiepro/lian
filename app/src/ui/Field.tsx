import { keymap, platform, signal, split, Text, View, type JSX, type ViewRef } from "nsh";
import { t } from "nsh/i18n";
import { Checkbox } from "nsh/base";
import { Icon } from "./Icon";
import { Kbd } from "./Surface";
import { TextField, type TextFieldProps } from "./TextField";
import { focusRing, hoverMotion } from "./motion";
import { fontSize } from "./typography";

export { TextField, type TextFieldProps } from "./TextField";
export { Toggle, Toggle as SwitchField, type ToggleProps, type ToggleProps as SwitchFieldProps } from "./Toggle";

export interface SearchFieldProps extends TextFieldProps { shortcut?: string; }
export function SearchField(props: SearchFieldProps) {
  const [own, rest] = split(props, ["shortcut"]);
  return <TextField {...rest} accessibilityLabel={rest.accessibilityLabel ?? rest.label ?? t("palette.search")}
    placeholder={rest.placeholder ?? t("palette.search_placeholder")}
    leading={<Icon name="search" size="sm" tone="muted-foreground" />}
    trailing={platform.desktop ? <Kbd label={own.shortcut ?? keymap.label("mod+k")} /> : undefined} />;
}

/** NSH 0.9 has no Textarea export: multiline Input preserves native editing and composition. */
export function TextareaField(props: TextFieldProps) {
  return <TextField {...props} multiline submitBehavior={props.submitBehavior ?? "newline"} />;
}

export interface CheckboxFieldProps {
  label: string;
  leading?: JSX.Element;
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  loading?: boolean;
  helper?: string;
  error?: string;
  onChange: (checked: boolean) => void;
}

/** Contact Compare selection with a real native Checkbox, not a drawn press target. */
export function CheckboxField(props: CheckboxFieldProps) {
  const description = signal<ViewRef>();
  const message = () => props.error || props.helper;
  return <View class="gap-1.5">
    <Checkbox checked={props.checked} indeterminate={props.indeterminate} disabled={props.disabled || props.loading}
      invalid={!!props.error} accessibilityLabel={props.label} accessibilityState={{ busy: !!props.loading }}
      accessibilityDescribedBy={message() ? description() ?? null : null}
      onChange={({ checked }) => props.onChange(checked)}
      class={`flex-row items-center gap-2 rounded-(--radius) py-1 hover:bg-elevated active:bg-accent-active disabled:opacity-45 ${!platform.desktop && platform.idiom !== "terminal" ? (platform.os === "android" ? "min-h-12" : "min-h-11") : "min-h-7"} ${focusRing} ${hoverMotion}`}
      indicatorClass={`size-4 items-center justify-center rounded-(--radius) border bg-card checked:bg-primary checked:border-primary indeterminate:bg-primary indeterminate:border-primary ${props.error ? "border-status-failed" : "border-muted-foreground"} ${hoverMotion}`}
      indicator={<If when={props.loading} else={<If when={props.indeterminate} else={<If when={props.checked}><Icon name="check" size="sm" tone="primary-foreground" /></If>}>
        <View accessibilityElementsHidden class="h-px w-2 bg-primary-foreground" />
      </If>}><Icon name="refresh-cw" size="sm" tone={props.checked || props.indeterminate ? "primary-foreground" : "muted-foreground"} /></If>}>
      <If when={props.leading}>{props.leading}</If>
      <Text class="text-foreground" style={{ fontSize: fontSize("sm") }}>{props.label}</Text>
    </Checkbox>
    <If when={message()}><Text ref={description} class={props.error ? "text-status-failed" : "text-muted-foreground"} style={{ fontSize: fontSize("xs") }}>{message()}</Text></If>
  </View>;
}
