import { Text, View } from "nsh";
import { Select as BaseSelect, type SelectItem } from "nsh/base";

export type SelectSize = "xs" | "sm" | "md";

export function Select(props: {
  items: SelectItem[];
  value: string | null;
  placeholder?: string;
  accessibilityLabel: string;
  size?: SelectSize;
  disabled?: boolean;
  onChange: (value: string | null) => void;
}) {
  const selectedTitle = () => {
    const match = props.items.find((item) => item.value === props.value);
    return match ? match.title : (props.placeholder ?? "");
  };

  const triggerSizeClass = () => {
    switch (props.size ?? "sm") {
      case "xs":
        return "px-2 py-1";
      case "md":
        return "px-3 py-2 min-h-10";
      default:
        return "px-2.5 py-1.5";
    }
  };

  const textSizeClass = () => (props.size === "xs" ? "text-xs" : "text-sm");

  return (
    <BaseSelect
      items={props.items}
      value={props.value}
      placeholder={props.placeholder}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      onChange={({ value }) => props.onChange(value)}
      popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md transition-opacity"
      listClass="flex-col gap-0.5"
      itemClass="group flex-row items-center justify-between rounded-(--radius) px-2.5 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:bg-primary selected:text-primary-foreground disabled:opacity-45"
      trigger={
        <View
          class={`flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-secondary hover:bg-accent ${triggerSizeClass()}`}
        >
          <Text class={`${textSizeClass()} font-medium text-secondary-foreground`}>
            {selectedTitle()}
          </Text>
        </View>
      }
    />
  );
}
