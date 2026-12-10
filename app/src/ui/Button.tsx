import type { JSX } from "nsh";
import { Text } from "nsh";
import { Button as BaseButton, Link as BaseLink } from "nsh/base";
import { instantMotion } from "./motion";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
export type ButtonSize = "xs" | "sm" | "md";

/** An external link with the small ghost-button treatment. */
export function LinkButton(props: { label: string; href: string }) {
  return (
    <BaseLink
      href={props.href}
      accessibilityLabel={props.label}
      class={`flex-row items-center justify-center gap-1.5 rounded-(--radius) bg-transparent px-2.5 py-1.5 hover:bg-accent/70 active:bg-accent focus-visible:ring-2 focus-visible:ring-ring transition-colors ${instantMotion}`}
    >
      <Text class="text-sm text-foreground">{props.label}</Text>
    </BaseLink>
  );
}

export function Button(props: {
  label?: string;
  children?: JSX.Element;
  variant?: ButtonVariant;
  size?: ButtonSize;
  selected?: boolean;
  disabled?: boolean;
  accessibilityLabel?: string;
  onPress?: () => void;
}) {
  const variantClass = () => {
    switch (props.variant ?? "secondary") {
      case "primary":
        return "bg-primary active:bg-primary/85";
      case "danger":
        return "bg-status-failed-soft border border-status-failed/40 active:opacity-80";
      case "ghost":
        return "bg-transparent hover:bg-accent/70 active:bg-accent";
      default:
        return "bg-secondary border border-border hover:bg-accent active:opacity-85";
    }
  };

  const textClass = () => {
    switch (props.variant ?? "secondary") {
      case "primary":
        return "text-primary-foreground font-medium";
      case "danger":
        return "text-status-failed font-medium";
      case "ghost":
        return "text-foreground";
      default:
        return "text-secondary-foreground font-medium";
    }
  };

  const sizeClass = () => {
    switch (props.size ?? "sm") {
      case "xs":
        return "px-2 py-1";
      case "md":
        return "px-3.5 py-2";
      default:
        return "px-2.5 py-1.5";
    }
  };

  const textSize = () => (props.size === "xs" ? "text-xs" : "text-sm");

  return (
    <BaseButton
      disabled={props.disabled}
      selected={props.selected}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      onPress={props.onPress}
      class={`flex-row items-center justify-center gap-1.5 rounded-(--radius) ${variantClass()} ${sizeClass()} selected:bg-primary selected:border-primary disabled:opacity-45`}
    >
      <If when={props.label !== undefined} else={props.children}>
        <Text class={`${textSize()} ${props.selected ? "text-primary-foreground font-medium" : textClass()}`}>
          {props.label}
        </Text>
      </If>
    </BaseButton>
  );
}
