import { Text } from "nsh";
import { Tab, Tabs } from "nsh/base";
import type { BoardConfig } from "../store/types";

export function BoardTabs(props: {
  boards: BoardConfig[];
  activeId: string;
  onSelect: (id: string) => void;
}) {
  return (
    <Tabs
      orientation="horizontal"
      accessibilityLabel="Boards"
      indicatorClass="inset-y-0.5 rounded-(--radius) bg-card border border-border"
      class="flex-row items-center gap-1 rounded-(--radius) bg-muted p-1"
    >
      <Each of={props.boards} key={(b) => b.id}>
        {(board) => (
          <Tab
            selected={board().id === props.activeId}
            onPress={() => props.onSelect(board().id)}
            class="group px-3 py-1 rounded-(--radius)"
          >
            <Text class="text-sm text-muted-foreground group-selected:text-foreground group-selected:font-semibold">
              {board().name}
            </Text>
          </Tab>
        )}
      </Each>
    </Tabs>
  );
}
