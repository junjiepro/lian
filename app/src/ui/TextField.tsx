import { type AutoCapitalize, type KeyboardType, type ReturnKeyType, Text, View } from "nsh";
import { Input } from "nsh/base";

export function TextField(props: {
  label?: string;
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
  placeholder?: string;
  masked?: boolean;
  keyboardType?: KeyboardType;
  autoCapitalize?: AutoCapitalize;
  autoCorrect?: boolean;
  returnKeyType?: ReturnKeyType;
  helper?: string;
  size?: "sm" | "md";
}) {
  const inputSizeClass = () =>
    props.size === "md" ? "px-3 py-2.5 text-sm min-h-11" : "px-2.5 py-1.5 text-xs";

  return (
    <View class="flex-col gap-1">
      <If when={Boolean(props.label)}>
        <Text class="text-xs font-medium text-muted-foreground">{props.label}</Text>
      </If>
      <Input
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        onSubmit={props.onSubmit}
        placeholder={props.placeholder}
        masked={props.masked}
        keyboardType={props.keyboardType}
        autoCapitalize={props.autoCapitalize}
        autoCorrect={props.autoCorrect}
        returnKeyType={props.returnKeyType}
        class={`rounded-(--radius) border border-input bg-background text-foreground focus:border-ring ${inputSizeClass()}`}
      />
      <If when={Boolean(props.helper)}>
        <Text class="text-xs text-muted-foreground">{props.helper}</Text>
      </If>
    </View>
  );
}
