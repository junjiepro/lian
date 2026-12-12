import { split, Text, type JSX } from "nsh";
import { Tooltip as BaseTooltip, type TooltipProps as BaseTooltipProps } from "nsh/base";
import { Kbd } from "./Surface";
import { popupHiddenStyle, popupMotionStyle, popupSurface } from "./motion";

export interface TooltipProps extends BaseTooltipProps {
  label?: string;
  shortcut?: string;
  children?: JSX.Element;
}

/** Attach through a control's tooltip prop; never gate a touch action behind hover. */
export function Tooltip(props: TooltipProps) {
  const [own, rest] = split(props, ["label", "shortcut", "children", "class", "style"]);
  return <BaseTooltip {...rest} class={`${popupSurface} flex-row items-center gap-2 px-2 py-1 ${own.class ?? ""}`}
    style={[popupMotionStyle(), own.style]} startingStyle={popupHiddenStyle()} endingStyle={popupHiddenStyle()}>
    <If when={own.label !== undefined} else={own.children}>
      <Text class="text-xs text-popover-foreground">{own.label}</Text>
    </If>
    <If when={own.shortcut}><Kbd label={own.shortcut} /></If>
  </BaseTooltip>;
}
