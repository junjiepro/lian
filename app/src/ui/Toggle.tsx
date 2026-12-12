import { platform, signal, Text, View, type ViewRef } from "nsh";
import { Switch } from "nsh/base";
import { Icon } from "./Icon";
import { fontSize } from "./typography";
import { focusRing, hoverMotion, motionEase } from "./motion";

export interface ToggleProps {
  label: string;
  checked: boolean;
  disabled?: boolean;
  loading?: boolean;
  helper?: string;
  error?: string;
  onChange: (checked: boolean) => void;
}

/** Legacy Toggle API; a native Switch with fully styled track and thumb. */
export function Toggle(props: ToggleProps) {
  const description = signal<ViewRef>();
  const message = () => props.error || props.helper;
  return <View class="gap-1.5">
    <Switch checked={props.checked} disabled={props.disabled || props.loading}
      accessibilityLabel={props.label} accessibilityState={{ busy: !!props.loading, invalid: !!props.error }}
      accessibilityDescribedBy={message() ? description() ?? null : null}
      onChange={({ checked }) => props.onChange(checked)}
      class={`flex-row items-center gap-2.5 rounded-(--radius) py-1 disabled:opacity-45 ${!platform.desktop && platform.idiom !== "terminal" ? (platform.os === "android" ? "min-h-12" : "min-h-11") : "min-h-7"} ${focusRing} ${hoverMotion}`}
      trackClass={`h-6 w-11 rounded-(--radius) border p-0.5 bg-muted checked:bg-primary checked:border-primary hover:bg-accent active:bg-accent-active checked:hover:bg-primary-hover checked:active:bg-primary-active ${props.error ? "border-status-failed" : "border-border-strong"} ${hoverMotion}`}
      thumbClass="h-4.5 w-4.5 rounded-(--radius) bg-muted-foreground checked:bg-primary-foreground checked:translate-x-5 transition-transform duration-150 motion-reduce:transition-none"
      thumbStyle={{ transitionTimingFunction: motionEase }}>
      <Text class="font-medium text-foreground" style={{ fontSize: fontSize("sm") }}>{props.label}</Text>
      <If when={props.loading}><Icon name="refresh-cw" size="sm" tone="muted-foreground" /></If>
    </Switch>
    <If when={message()}><Text ref={description} class={props.error ? "text-status-failed" : "text-muted-foreground"} style={{ fontSize: fontSize("xs") }}>{message()}</Text></If>
  </View>;
}
