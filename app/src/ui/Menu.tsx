import { split, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import { ContextMenu as BaseContextMenu, Menu as BaseMenu, MenuItem as BaseMenuItem, MenuSeparator as BaseMenuSeparator, Submenu as BaseSubmenu, type ContextMenuProps, type MenuProps, type MenuItemProps as BaseMenuItemProps, type SubmenuProps } from "nsh/base";
import { Icon, type IconName } from "./Icon";
import { controlSize } from "./Button";
import { Kbd } from "./Surface";
import { focusRing, hoverMotion, popupHiddenStyle, popupMotionStyle, popupSurface } from "./motion";
import { fontSize } from "./typography";

export type { ContextMenuProps, MenuProps } from "nsh/base";

export function Menu(props: MenuProps) {
  const [own, rest] = split(props, ["popupClass", "popupStyle", "children", "backdropClass"]);
  return <BaseMenu {...rest} offset={props.offset ?? 4}
    popupClass={`${popupSurface} min-w-40 p-1 ${own.popupClass ?? ""}`}
    popupStyle={[popupMotionStyle(), own.popupStyle]} popupStartingStyle={popupHiddenStyle()} popupEndingStyle={popupHiddenStyle()}
    backdropClass={own.backdropClass ?? "bg-sidebar/40"}>{own.children}</BaseMenu>;
}

export function ContextMenu(props: ContextMenuProps) {
  const [own, rest] = split(props, ["popupClass", "popupStyle", "children", "backdropClass"]);
  return <BaseContextMenu {...rest} offset={props.offset ?? 4}
    popupClass={`${popupSurface} min-w-40 p-1 ${own.popupClass ?? ""}`}
    popupStyle={[popupMotionStyle(), own.popupStyle]} popupStartingStyle={popupHiddenStyle()} popupEndingStyle={popupHiddenStyle()}
    backdropClass={own.backdropClass ?? "bg-sidebar/40"}>{own.children}</BaseContextMenu>;
}

export interface MenuItemProps extends BaseMenuItemProps { label?: string; icon?: IconName; leading?: JSX.Element; shortcut?: string; loading?: boolean; error?: boolean; }
export function MenuItem(props: MenuItemProps) {
  const [own, rest] = split(props, ["label", "icon", "leading", "shortcut", "loading", "error", "class", "children", "disabled"]);
  return <BaseMenuItem {...rest} disabled={own.disabled || own.loading}
    accessibilityLabel={props.accessibilityLabel ?? own.label}
    accessibilityState={{ ...props.accessibilityState, busy: !!own.loading, invalid: !!own.error }}
    class={`group flex-row items-center gap-2 rounded-(--radius) ${controlSize("sm")} hover:bg-accent focus:bg-accent active:bg-accent-active checked:bg-primary-soft disabled:opacity-45 ${focusRing} ${hoverMotion} ${own.error ? "border border-status-failed" : ""} ${own.class ?? ""}`}
    indicatorClass={props.indicatorClass ?? "size-4 items-center justify-center opacity-0 checked:opacity-100"}
    indicator={props.indicator ?? <Icon name="check" size="sm" tone="primary" />}>
    <View class="size-4 items-center justify-center shrink-0">
      <If when={own.leading} else={<If when={own.icon || own.loading}><Icon name={own.loading ? "refresh-cw" : own.icon!} size="sm" tone={props.destructive ? "status-failed" : "muted-foreground"} /></If>}>{own.leading}</If>
    </View>
    <If when={own.label !== undefined} else={own.children}>
      <Text class={`flex-1 ${props.destructive ? "text-status-failed" : "text-popover-foreground"}`} style={{ fontSize: fontSize("sm") }}>{own.label}</Text>
    </If>
    <If when={own.shortcut}><Kbd label={own.shortcut} /></If>
  </BaseMenuItem>;
}

/** Shares the native menu separator behavior in terminal cells. */
export function MenuSeparator() { return <BaseMenuSeparator class="my-1 h-px bg-border" />; }

export interface StyledSubmenuProps extends SubmenuProps { label?: string; icon?: IconName; loading?: boolean; error?: boolean; }
/** Cascades on Desktop; replaces the current menu level on Mobile. Never expands inline. */
export function Submenu(props: StyledSubmenuProps) {
  const [own, rest] = split(props, ["label", "icon", "trigger", "back", "children", "loading", "error", "disabled"]);
  return <BaseSubmenu {...rest} disabled={own.disabled || own.loading}
    accessibilityLabel={props.accessibilityLabel ?? own.label}
    accessibilityState={{ ...props.accessibilityState, busy: !!own.loading, invalid: !!own.error }}
    trigger={own.trigger ?? <View accessibilityLabel={own.label} class={`flex-row items-center gap-2 rounded-(--radius) ${controlSize("sm")} hover:bg-accent focus:bg-accent active:bg-accent-active aria-expanded:bg-primary-soft disabled:opacity-45 ${own.error ? "border border-status-failed" : ""} ${focusRing} ${hoverMotion}`}>
      <View class="size-4 items-center justify-center"><If when={own.icon || own.loading}><Icon name={own.loading ? "refresh-cw" : own.icon!} size="sm" tone="muted-foreground" /></If></View>
      <Text class="flex-1 text-popover-foreground" style={{ fontSize: fontSize("sm") }}>{own.label}</Text>
      <Icon name="chevron-right" size="sm" tone="muted-foreground" />
    </View>}
    back={own.back ?? <View class={`flex-row items-center gap-2 rounded-(--radius) ${controlSize("sm")} hover:bg-accent active:bg-accent-active ${focusRing}`}>
      <Icon name="chevron-right" class="rotate-180" size="sm" /><Text class="text-popover-foreground" style={{ fontSize: fontSize("sm") }}>{t("common.back")}</Text>
    </View>}>{own.children}</BaseSubmenu>;
}
