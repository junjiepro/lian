import { platform, split, Text } from "nsh";
import { Button as BaseButton, Link as BaseLink, type ButtonProps as BaseButtonProps } from "nsh/base";
import { Icon, type IconName, type IconTone } from "./Icon";
import { Tooltip } from "./Tooltip";
import { focusRing, iconPressMotion, motionEase, pressMotion } from "./motion";
import { fontSize } from "./typography";

export type ButtonVariant = "primary" | "secondary" | "outline" | "ghost" | "danger";
export type ButtonSize = "xs" | "sm" | "md";

/** Shared control geometry. Touch targets grow rather than shrinking the desktop design. */
export function controlSize(size: ButtonSize = "md"): string {
  const mobile = platform.idiom !== "terminal" && !platform.desktop;
  const height = mobile ? (platform.os === "android" ? "min-h-12" : "min-h-11")
    : size === "xs" ? "min-h-6" : size === "sm" ? "min-h-7" : "min-h-8";
  return `${height} ${size === "xs" ? "px-2 py-0.5" : size === "sm" ? "px-2.5 py-1" : "px-3 py-1.5"}`;
}

export function buttonVariantClass(variant: ButtonVariant = "secondary", surface: "default" | "sidebar" = "default"): string {
  if (surface === "sidebar" && (variant === "ghost" || variant === "outline")) {
    return `${variant === "outline" ? "border border-sidebar-border " : ""}bg-transparent hover:bg-sidebar-hover active:bg-sidebar-selected`;
  }
  switch (variant) {
    case "primary": return "bg-primary hover:bg-primary-hover active:bg-primary-active";
    case "outline": return "border border-border-strong bg-transparent hover:bg-accent active:bg-accent-active";
    case "ghost": return "bg-transparent hover:bg-accent active:bg-accent-active";
    case "danger": return "border border-status-failed/40 bg-status-failed-soft hover:bg-status-failed/15 active:bg-status-failed/25";
    default: return "border border-border bg-secondary hover:bg-accent active:bg-accent-active";
  }
}

function buttonTone(variant?: ButtonVariant, selected?: boolean, surface?: "default" | "sidebar"): IconTone {
  if (surface === "sidebar" && (variant === "ghost" || variant === "outline")) return "sidebar-foreground";
  if (selected && variant !== "primary") return "primary";
  return variant === "primary" ? "primary-foreground" : variant === "danger" ? "status-failed" : "foreground";
}

function buttonSelectionClass(variant: ButtonVariant = "secondary", surface?: "default" | "sidebar"): string {
  if (surface === "sidebar" && (variant === "ghost" || variant === "outline")) {
    return "selected:bg-sidebar-selected selected:border-sidebar-border";
  }
  return `${variant === "primary" ? "selected:bg-primary" : "selected:bg-primary-soft"} selected:border-primary`;
}

export interface ButtonProps extends Omit<BaseButtonProps, "busy"> {
  label?: string;
  variant?: ButtonVariant;
  /** Match quiet controls to the surface they sit on. */
  surface?: "default" | "sidebar";
  size?: ButtonSize;
  icon?: IconName;
  loading?: boolean;
  error?: boolean;
}

/** Contact Lightbox command control; existing label/children/selected API is retained. */
export function Button(props: ButtonProps) {
  const [own, rest] = split(props, ["label", "variant", "surface", "size", "icon", "loading", "error", "children", "class", "style", "disabled", "accessibilityLabel"]);
  return <BaseButton {...rest}
    disabled={own.disabled || own.loading} busy={own.loading}
    accessibilityLabel={own.accessibilityLabel ?? own.label}
    accessibilityState={{ ...props.accessibilityState, invalid: !!own.error, busy: !!own.loading }}
    class={`flex-row items-center justify-center gap-1.5 rounded-(--radius) ${buttonVariantClass(own.variant, own.surface)} ${controlSize(own.size)} ${focusRing} ${pressMotion} ${buttonSelectionClass(own.variant, own.surface)} disabled:opacity-45 ${own.error ? "border border-status-failed" : ""} ${own.class ?? ""}`}
    style={[{ transitionTimingFunction: motionEase }, own.style]}>
    <If when={own.loading} else={<If when={own.icon}>{(icon) => <Icon name={icon()} size={own.size === "xs" ? "sm" : "md"} tone={buttonTone(own.variant, props.selected, own.surface)} />}</If>}>
      <Icon name="refresh-cw" size={own.size === "xs" ? "sm" : "md"} tone={buttonTone(own.variant, props.selected, own.surface)} />
    </If>
    <If when={own.label !== undefined} else={own.children}>
      <Text class={`font-medium text-${buttonTone(own.variant, props.selected, own.surface)}`} style={{ fontSize: fontSize(own.size === "xs" ? "xs" : "sm") }}>{own.label}</Text>
    </If>
  </BaseButton>;
}

export interface IconButtonProps extends Omit<ButtonProps, "label" | "children" | "icon" | "accessibilityLabel"> {
  icon: IconName;
  accessibilityLabel: string;
  tooltip?: string;
  shortcut?: string;
}

/** A square named action; hover explanations never carry touch-required information. */
export function IconButton(props: IconButtonProps) {
  const [own, rest] = split(props, ["icon", "accessibilityLabel", "tooltip", "shortcut", "class", "style", "size", "variant", "surface", "loading", "error", "disabled"]);
  const dimensions = () => !platform.desktop && platform.idiom !== "terminal"
    ? (platform.os === "android" ? "min-h-12 min-w-12" : "min-h-11 min-w-11")
    : own.size === "xs" ? "size-6" : own.size === "sm" ? "size-7" : "size-8";
  return <BaseButton {...rest} disabled={own.disabled || own.loading} busy={own.loading}
    accessibilityLabel={own.accessibilityLabel}
    accessibilityState={{ ...props.accessibilityState, invalid: !!own.error, busy: !!own.loading }}
    tooltip={<Tooltip label={own.tooltip ?? own.accessibilityLabel} shortcut={own.shortcut} />}
    class={`items-center justify-center shrink-0 rounded-(--radius) ${dimensions()} ${buttonVariantClass(own.variant ?? "ghost", own.surface)} ${focusRing} ${iconPressMotion} ${buttonSelectionClass(own.variant ?? "ghost", own.surface)} disabled:opacity-45 ${own.error ? "border border-status-failed" : ""} ${own.class ?? ""}`}
    style={[{ transitionTimingFunction: motionEase }, own.style]}>
    <Icon name={own.loading ? "refresh-cw" : own.icon} size={own.size === "xs" ? "sm" : "md"} tone={buttonTone(own.variant ?? "ghost", props.selected, own.surface)} />
  </BaseButton>;
}

export interface LinkButtonProps {
  label: string;
  href: string;
  size?: ButtonSize;
  surface?: "default" | "sidebar";
  disabled?: boolean;
  loading?: boolean;
  error?: boolean;
}

/** External HTTP(S)/mailto URLs only. Internal destinations are commands or navigation. */
export function LinkButton(props: LinkButtonProps) {
  const external = () => /^(https?:\/\/[^\s/]+|mailto:[^\s@]+@[^\s@]+)$/i.test(props.href)
    || /^https?:\/\/[^\s/]+\//i.test(props.href);
  const sidebar = () => props.surface === "sidebar";
  return <BaseLink href={external() ? props.href : undefined} openWith="system"
    disabled={props.disabled || props.loading || !external()} accessibilityLabel={props.label}
    accessibilityState={{ invalid: !!props.error, busy: !!props.loading }}
    class={`flex-row items-center justify-center gap-1.5 rounded-(--radius) bg-transparent cursor-pointer disabled:opacity-45 ${sidebar() ? "hover:bg-sidebar-hover active:bg-sidebar-selected" : "hover:bg-accent active:bg-accent-active"} ${props.error ? "border border-status-failed" : ""} ${controlSize(props.size ?? "sm")} ${focusRing} ${pressMotion}`}
    style={{ transitionTimingFunction: motionEase }}>
    <Text class={sidebar() ? "text-sidebar-foreground" : "text-foreground"} style={{ fontSize: fontSize("sm") }}>{props.label}</Text>
    <Icon name={props.loading ? "refresh-cw" : "arrow-up-right"} size="sm" tone={sidebar() ? "sidebar-muted" : "muted-foreground"} />
  </BaseLink>;
}
