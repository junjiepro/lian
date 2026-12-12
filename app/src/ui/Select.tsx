import { split, Text, View, type ViewRef } from "nsh";
import { Select as BaseSelect, type SelectItem, type SelectProps as BaseSelectProps } from "nsh/base";
import { controlSize, type ButtonSize } from "./Button";
import { Icon } from "./Icon";
import { Skeleton } from "./Surface";
import { focusRing, hoverMotion, popupHiddenStyle, popupMotionStyle, popupSurface } from "./motion";
import { fontSize } from "./typography";

export type { SelectItem } from "nsh/base";
export type SelectSize = ButtonSize;
export interface SelectProps extends Omit<BaseSelectProps, "onChange" | "trigger"> {
  items: SelectItem[];
  value: string | null;
  accessibilityLabel: string;
  size?: SelectSize;
  surface?: "default" | "sidebar";
  loading?: boolean;
  error?: string;
  onChange: (value: string | null) => void;
  accessibilityDescribedBy?: ViewRef | null;
}

/** The native Select owns width, typeahead, sheet presentation and keyboard dismissal. */
export function Select(props: SelectProps) {
  const [own, rest] = split(props, ["size", "surface", "loading", "error", "onChange", "popupClass", "popupStyle", "itemClass", "itemStyle", "listClass", "class", "disabled"]);
  const title = () => props.items.find((item) => item.value === props.value)?.title ?? props.placeholder ?? "";
  const sidebar = () => own.surface === "sidebar";
  return <BaseSelect {...rest} disabled={own.disabled || own.loading} onChange={({ value }) => own.onChange(value)}
    class={own.class}
    popupClass={`${popupSurface} p-1 ${own.popupClass ?? ""}`} popupStyle={[popupMotionStyle(), own.popupStyle]}
    popupStartingStyle={popupHiddenStyle()} popupEndingStyle={popupHiddenStyle()}
    listClass={`flex-col gap-0.5 ${own.listClass ?? ""}`}
    itemClass={`group flex-row items-center justify-between rounded-(--radius) ${controlSize("sm")} text-popover-foreground hover:bg-accent focus:bg-accent selected:bg-primary-soft selected:text-primary disabled:opacity-45 ${focusRing} ${hoverMotion} ${own.itemClass ?? ""}`}
    itemStyle={[{ fontSize: fontSize("sm") }, own.itemStyle]}
    trigger={<View accessibilityState={{ invalid: !!own.error, busy: !!own.loading }}
      class={`flex-row items-center justify-between gap-2 rounded-(--radius) border disabled:opacity-45 ${sidebar() ? "bg-sidebar-hover border-sidebar-border hover:bg-sidebar-selected active:bg-sidebar-selected aria-expanded:bg-sidebar-selected" : `bg-card hover:bg-elevated active:bg-accent-active aria-expanded:bg-accent ${own.error ? "border-status-failed" : "border-input"}`} ${controlSize(own.size ?? "sm")} ${focusRing} ${hoverMotion}`}>
      <If when={own.loading} else={<Text class={`flex-1 ${sidebar() ? "text-sidebar-foreground" : "text-foreground"}`} style={{ fontSize: fontSize(own.size === "xs" ? "xs" : "sm") }}>{title()}</Text>}>
        <Skeleton class="w-16" />
      </If>
      <Icon name="chevron-down" size="sm" tone={sidebar() ? "sidebar-muted" : "muted-foreground"} />
    </View>} />;
}
