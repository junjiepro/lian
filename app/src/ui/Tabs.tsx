import { split, Text, token } from "nsh";
import { Tab as BaseTab, Tabs as BaseTabs, Toggle as BaseToggle, ToggleGroup, type TabProps as BaseTabProps, type TabsProps as BaseTabsProps } from "nsh/base";
import { controlSize, type ButtonSize } from "./Button";
import { Icon, type IconName } from "./Icon";
import { focusRing, hoverMotion, motionEase } from "./motion";
import { fontSize } from "./typography";

/** Native moving selection behind the tabs; no JS layout or selection mirror. */
export function Tabs(props: BaseTabsProps) {
  const [own, rest] = split(props, ["class", "indicatorClass", "style", "children"]);
  return <BaseTabs {...rest} orientation={props.orientation ?? "horizontal"}
    indicatorClass={own.indicatorClass ?? "inset-y-1 rounded-(--radius) bg-primary-soft border border-primary/25"}
    class={`flex-row items-center gap-1 rounded-(--radius) bg-muted p-1 ${own.class ?? ""}`}
    style={own.style}>{own.children}</BaseTabs>;
}

export interface TabProps extends BaseTabProps { label?: string; size?: ButtonSize; icon?: IconName; loading?: boolean; error?: boolean; }
export function Tab(props: TabProps) {
  const [own, rest] = split(props, ["label", "size", "icon", "loading", "error", "class", "style", "children", "disabled"]);
  return <BaseTab {...rest} disabled={own.disabled || own.loading} accessibilityLabel={props.accessibilityLabel ?? own.label}
    accessibilityState={{ ...props.accessibilityState, busy: !!own.loading, invalid: !!own.error }}
    class={`group flex-row items-center justify-center gap-1.5 rounded-(--radius) hover:bg-accent active:bg-accent-active disabled:opacity-45 ${controlSize(own.size ?? "sm")} ${focusRing} ${hoverMotion} ${own.error ? "border border-status-failed" : ""} ${own.class ?? ""}`}
    style={[{ transitionTimingFunction: motionEase }, own.style]}>
    <If when={own.icon || own.loading}><Icon name={own.loading ? "refresh-cw" : own.icon!} size="sm" tone={props.selected ? "primary" : "muted-foreground"} /></If>
    <If when={own.label !== undefined} else={own.children}>
      <Text class="text-muted-foreground group-selected:text-primary group-selected:font-medium" style={{ fontSize: fontSize("sm") }}>{own.label}</Text>
    </If>
  </BaseTab>;
}

export interface SegmentItem { value: string; label: string; disabled?: boolean; icon?: IconName; }
export interface SegmentedControlProps {
  items: SegmentItem[];
  value: string;
  onChange: (value: string) => void;
  accessibilityLabel: string;
  size?: ButtonSize;
  disabled?: boolean;
  loading?: boolean;
  error?: boolean;
}

/** Single-choice ToggleGroup, with one joined silhouette and native arrow navigation. */
export function SegmentedControl(props: SegmentedControlProps) {
  return <ToggleGroup axis="horizontal" disabled={props.disabled || props.loading} accessibilityLabel={props.accessibilityLabel}
    accessibilityState={{ busy: !!props.loading, invalid: !!props.error }}
    class={`flex-row rounded-(--radius) border bg-muted ${props.error ? "border-status-failed" : "border-border"}`}>
    <Each of={props.items} key={(item) => item.value}>{(item, index) =>
      <BaseToggle pressed={props.value === item().value} disabled={item().disabled}
        accessibilityLabel={item().label} onChange={() => props.onChange(item().value)}
        class={`group flex-row items-center justify-center gap-1.5 hover:bg-accent active:bg-accent-active aria-pressed:bg-primary-soft disabled:opacity-45 ${controlSize(props.size ?? "sm")} ${index() > 0 ? "border-l border-border" : ""} ${focusRing} ${hoverMotion}`}
        style={{ transitionTimingFunction: motionEase,
          borderTopLeftRadius: index() === 0 ? token("radius") : 0,
          borderBottomLeftRadius: index() === 0 ? token("radius") : 0,
          borderTopRightRadius: index() === props.items.length - 1 ? token("radius") : 0,
          borderBottomRightRadius: index() === props.items.length - 1 ? token("radius") : 0 }}>
        <If when={item().icon || props.loading}><Icon name={props.loading ? "refresh-cw" : item().icon!} size="sm" tone={props.value === item().value ? "primary" : "muted-foreground"} /></If>
        <Text class="text-muted-foreground group-aria-pressed:text-primary group-aria-pressed:font-medium" style={{ fontSize: fontSize("sm") }}>{item().label}</Text>
      </BaseToggle>
    }</Each>
  </ToggleGroup>;
}
