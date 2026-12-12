import { signal, split, Text, View, type JSX, type ViewRef } from "nsh";
import { Input, type InputProps } from "nsh/base";
import { t } from "nsh/i18n";
import { controlSize, type ButtonSize } from "./Button";
import { Skeleton } from "./Surface";
import { hoverMotion } from "./motion";
import { fontSize } from "./typography";

export interface TextFieldProps extends Omit<InputProps, "onChange" | "onSubmit" | "children"> {
  label?: string;
  /** A single native terminal input row; its label lives in the surrounding key/filter band. */
  density?: "cell";
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
  helper?: string;
  error?: string;
  size?: ButtonSize;
  loading?: boolean;
  leading?: JSX.Element;
  trailing?: JSX.Element;
}

/** Controlled native field with linked label, help/error, and a shared outward focus boundary. */
export function TextField(props: TextFieldProps) {
  const [own, rest] = split(props, ["label", "density", "onChange", "onSubmit", "helper", "error", "size", "loading", "leading", "trailing", "class", "style", "disabled"]);
  if (props.density === "cell") return <Input {...rest} disabled={own.disabled || own.loading}
    accessibilityLabel={props.accessibilityLabel ?? own.label ?? t("common.input")}
    onChange={({ value }) => own.onChange(value)} onSubmit={() => own.onSubmit?.()}
    class={`h-[16px] flex-1 min-w-0 p-0 rounded-none bg-transparent font-mono text-foreground ${own.class ?? ""}`} style={own.style} />;
  const description = signal<ViewRef>();
  const message = () => own.error || own.helper;
  return <View class="gap-1.5">
    <If when={own.label}><Text class="font-medium text-foreground" style={{ fontSize: fontSize("sm") }}>{own.label}</Text></If>
    <View accessibilityState={{ disabled: !!own.disabled || !!own.loading }}
      class={`flex-row items-center gap-2 rounded-(--radius) border bg-card hover:border-border-strong focus-within:border-ring focus-within:ring-2 focus-within:ring-ring focus-within:ring-offset-2 focus-within:ring-offset-background disabled:opacity-45 ${own.error ? "border-status-failed" : "border-input"} ${hoverMotion}`}>
      <If when={own.leading}><View class="pl-2.5">{own.leading}</View></If>
      <Input {...rest} disabled={own.disabled || own.loading} readonly={props.readonly || own.loading}
        accessibilityLabel={props.accessibilityLabel ?? own.label ?? props.placeholder ?? t("common.input")}
        accessibilityState={{ ...props.accessibilityState, invalid: !!own.error, busy: !!own.loading }}
        accessibilityDescribedBy={message() ? description() ?? null : props.accessibilityDescribedBy}
        onChange={({ value }) => own.onChange(value)} onSubmit={() => own.onSubmit?.()}
        class={`flex-1 min-w-0 rounded-(--radius) bg-transparent text-foreground disabled:opacity-45 ${controlSize(own.size ?? "sm")} ${props.multiline ? "min-h-24" : ""} ${own.class ?? ""}`}
        style={[{ fontSize: fontSize("sm") }, own.style]} />
      <If when={own.loading}><Skeleton class="w-6 mr-2.5" /></If>
      <If when={own.trailing}><View class="pr-2.5">{own.trailing}</View></If>
    </View>
    <If when={message()}>
      <Text ref={description} accessibilityLiveRegion={own.error ? "polite" : "none"}
        class={own.error ? "text-status-failed" : "text-muted-foreground"} style={{ fontSize: fontSize("xs") }}>{message()}</Text>
    </If>
  </View>;
}
