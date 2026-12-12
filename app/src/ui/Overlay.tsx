import { createMotion, platform, split, Text, View, type JSX } from "nsh";
import { AlertDialog as BaseAlertDialog, Dialog as BaseDialog, Popover as BasePopover, Sheet as BaseSheet,
  type AlertDialogOptions, type DialogProps as BaseDialogProps, type PopoverProps, type SheetProps as BaseSheetProps } from "nsh/base";
import { motionBezier, motionDistance, motionDuration, motionScale, popupHiddenStyle, popupMotionStyle, popupSurface, prefersReducedMotion } from "./motion";
import { fontSize } from "./typography";

export interface DialogProps extends BaseDialogProps {
  title: string;
  description?: string;
  footer?: JSX.Element;
}

function DialogContent(props: { title: string; description?: string; children?: JSX.Element; footer?: JSX.Element }) {
  const enter = createMotion({ enter: {
    keyframes: { opacity: [0, 1], translateY: [motionDistance.dialog, 0], scale: [motionScale.enter, 1] },
    duration: motionDuration.dialog, easing: motionBezier,
  } });
  return <View class="gap-4" style={prefersReducedMotion() ? undefined : enter.style}>
    <View class="gap-1.5">
      <Text role="header" class="font-semibold text-popover-foreground" style={{ fontSize: fontSize("lg") }}>{props.title}</Text>
      <If when={props.description}><Text class="text-muted-foreground" style={{ fontSize: fontSize("sm") }}>{props.description}</Text></If>
    </View>
    {props.children}
    <If when={props.footer}><View class="flex-row justify-end gap-2">{props.footer}</View></If>
  </View>;
}

/** Reserved for Command Palette and AI Remix. Base owns Escape, focus trap and restoration. */
export function Dialog(props: DialogProps) {
  const [own, rest] = split(props, ["title", "description", "footer", "children", "class", "backdropClass"]);
  return <BaseDialog {...rest} closeOnEscape={props.closeOnEscape ?? true} animation={prefersReducedMotion() ? "none" : "fade"}
    accessibilityLabel={props.accessibilityLabel ?? own.title} accessibilityDescription={props.accessibilityDescription ?? own.description}
    backdropClass={own.backdropClass ?? (platform.desktop ? "bg-transparent" : "bg-sidebar/40")}
    class={`m-auto w-[420px] max-w-full rounded-(--radius-lg) border border-border bg-popover p-5 shadow-lg ${own.class ?? ""}`}>
    <DialogContent title={own.title} description={own.description} footer={own.footer}>{own.children}</DialogContent>
  </BaseDialog>;
}

/** NSH 0.9 exposes the native alert module, not a JSX AlertDialog. Keep system action roles. */
export const AlertDialog = {
  show(options: AlertDialogOptions) {
    return BaseAlertDialog.show({ ...options, closeOnEscape: options.closeOnEscape ?? true });
  },
};
export type { AlertDialogAction, AlertDialogOptions, AlertDialogResult } from "nsh/base";

export interface SheetProps extends BaseSheetProps { title?: string; description?: string; }
/** Narrow-window Inspector or drawer; the native Sheet owns rise, swipe, Escape and focus. */
export function Sheet(props: SheetProps) {
  const [own, rest] = split(props, ["title", "description", "children", "popupClass", "backdropClass", "footerClass"]);
  return <BaseSheet {...rest} closeOnEscape
    accessibilityLabel={props.accessibilityLabel ?? own.title}
    popupClass={`rounded-(--radius-lg) border border-border bg-popover p-4 gap-4 shadow-lg ${own.popupClass ?? ""}`}
    backdropClass={own.backdropClass ?? "bg-sidebar/40"}
    footerClass={`flex-row justify-end gap-2 border-t border-border p-3 ${own.footerClass ?? ""}`}
    grabberClass={props.grabberClass ?? "self-center h-1 w-8 rounded-(--radius) bg-border-strong my-2"}>
    <If when={own.title}><Text role="header" class="font-semibold text-popover-foreground" style={{ fontSize: fontSize("lg") }}>{own.title}</Text></If>
    <If when={own.description}><Text class="text-muted-foreground" style={{ fontSize: fontSize("sm") }}>{own.description}</Text></If>
    {own.children}
  </BaseSheet>;
}

export type { PopoverProps } from "nsh/base";
export function Popover(props: PopoverProps) {
  const [own, rest] = split(props, ["popupClass", "popupStyle", "children"]);
  return <BasePopover {...rest} closeOnEscape offset={props.offset ?? 4}
    popupClass={`${popupSurface} p-3 ${own.popupClass ?? ""}`}
    popupStyle={[popupMotionStyle(), own.popupStyle]} popupStartingStyle={popupHiddenStyle()} popupEndingStyle={popupHiddenStyle()}>
    {own.children}
  </BasePopover>;
}
