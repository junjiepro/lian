import { Text } from "nsh";
import { Switch } from "nsh/base";

export function Toggle(props: {
  label: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <Switch
      checked={props.checked}
      disabled={props.disabled}
      accessibilityLabel={props.label}
      onChange={({ checked }) => props.onChange(checked)}
      class="flex-row items-center gap-2.5 disabled:opacity-45"
      trackClass="h-6 w-11 rounded-full bg-muted border border-border p-0.5 checked:bg-primary checked:border-primary"
      thumbClass="h-4.5 w-4.5 rounded-full bg-card checked:translate-x-5 transition-transform"
    >
      <Text class="text-xs font-medium text-foreground">{props.label}</Text>
    </Switch>
  );
}
