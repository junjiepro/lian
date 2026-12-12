import { platform, reduceMotion, type Easing, type ViewStyle } from "nsh";

/** Operate motion: no page-load choreography, no telemetry animation. */
export const motionDuration = {
  hover: 120,
  press: 150,
  dialog: 160,
  layout: 200,
  panel: 220,
  pulse: 2400,
} as const;

export const motionEase = "cubic-bezier(0.22, 1, 0.36, 1)" as const;
export const motionBezier: Easing = [0.22, 1, 0.36, 1];
export const motionScale = { press: 0.97, iconPress: 0.95, enter: 0.97, preview: 1.02 } as const;
export const motionDistance = { compare: 12, dialog: -6 } as const;

/** Reactive NSH preference; terminal cells never animate. */
export function prefersReducedMotion(): boolean {
  return platform.idiom === "terminal" || reduceMotion();
}

/** Backward-compatible export used by the existing window layer. */
export const instantMotion = "duration-150 ease-out motion-reduce:transition-none";
export const hoverMotion = "transition-colors duration-120 ease-out motion-reduce:transition-none";
export const pressMotion = "transition duration-150 hover:duration-120 active:scale-[0.97] motion-reduce:transition-none motion-reduce:active:scale-100";
export const iconPressMotion = "transition duration-150 hover:duration-120 active:scale-[0.95] motion-reduce:transition-none motion-reduce:active:scale-100";
export const focusRing = "focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background";
export const popupSurface = "rounded-(--radius) border border-border bg-popover text-popover-foreground shadow-md";

/** Popup lifecycles stay in nsh/base, including their exit and focus restoration. */
export function popupMotionStyle(duration: number = motionDuration.press): ViewStyle {
  return {
    transitionProperty: "opacity, transform",
    transitionDuration: prefersReducedMotion() ? 0 : duration,
    transitionTimingFunction: motionEase,
  };
}

export function popupHiddenStyle(): ViewStyle {
  return prefersReducedMotion() ? {} : {
    opacity: 0,
    transform: [{ scale: motionScale.enter }, { translateY: motionDistance.dialog }],
  };
}
