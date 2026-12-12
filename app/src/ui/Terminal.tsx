import { split, Text } from "nsh";
import { Button as BaseButton, Toast as BaseToast, type ButtonProps as BaseButtonProps } from "nsh/base";

/** NSH 0.9's project-default physical cell boundary; onLayout/windowSize stay in points. */
export const terminalCell = { width: 8, height: 16 } as const;

export function CellToast(props: { message: string; onDismiss: () => void }) {
  return <BaseToast accessibilityLabel={props.message} onDismissRequest={props.onDismiss}
    class="h-[16px] shrink-0 bg-muted p-0 rounded-none">
    <Text class="font-mono text-foreground line-clamp-1">{props.message}</Text>
  </BaseToast>;
}

export interface CellButtonProps extends BaseButtonProps { label?: string; }

/** One-row terminal command/selection target, without GUI padding, radius or motion. */
export function CellButton(props: CellButtonProps) {
  const [own, rest] = split(props, ["label", "children", "class"]);
  return <BaseButton {...rest} accessibilityLabel={props.accessibilityLabel ?? own.label}
    class={`h-[16px] min-w-0 shrink-0 flex-row p-0 rounded-none bg-transparent hover:bg-muted active:bg-accent selected:bg-primary selected:text-primary-foreground focus-visible:bg-muted disabled:opacity-50 ${own.class ?? ""}`}>
    <If when={own.label !== undefined} else={own.children}>
      <Text class={`line-clamp-1 font-mono ${props.selected ? "font-semibold text-primary-foreground" : "text-foreground"}`}>{own.label}</Text>
    </If>
  </BaseButton>;
}
