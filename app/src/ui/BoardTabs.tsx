import { t } from "nsh/i18n";
import type { BoardConfig } from "../store/types";
import { Tab, Tabs } from "./Tabs";

export { Tab, Tabs, SegmentedControl } from "./Tabs";

/** Legacy board selection API, now using the Contact Lightbox tab treatment. */
export function BoardTabs(props: {
  boards: BoardConfig[];
  activeId: string;
  onSelect: (id: string) => void;
}) {
  return <Tabs accessibilityLabel={t("dashboard.boards")}>
    <Each of={props.boards} key={(board) => board.id}>{(board) =>
      <Tab selected={board().id === props.activeId} onPress={() => props.onSelect(board().id)} label={board().name} size="sm" />
    }</Each>
  </Tabs>;
}
