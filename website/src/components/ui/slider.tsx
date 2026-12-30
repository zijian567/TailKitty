"use client";

import * as React from "react";
import * as SliderPrimitive from "@radix-ui/react-slider";
import { cn } from "@/lib/utils";

export interface SliderProps
  extends React.ComponentPropsWithoutRef<typeof SliderPrimitive.Root> {
  accent?: "amber" | "ink";
}

export const Slider = React.forwardRef<
  React.ElementRef<typeof SliderPrimitive.Root>,
  SliderProps
>(({ className, accent = "amber", ...props }, ref) => (
  <SliderPrimitive.Root
    ref={ref}
    className={cn(
      "relative flex min-h-[44px] w-full touch-none select-none items-center py-2.5 cursor-pointer data-[disabled]:cursor-not-allowed data-[disabled]:opacity-45",
      className,
    )}
    {...props}
  >
    <SliderPrimitive.Track className="relative h-[8px] w-full grow overflow-hidden rounded-full bg-[#dcdcd9]">
      <SliderPrimitive.Range
        className={cn(
          "absolute h-full rounded-full",
          accent === "ink" ? "bg-[#050505]" : "bg-[#e9b53a]",
        )}
      />
    </SliderPrimitive.Track>
    <SliderPrimitive.Thumb className="relative block h-[22px] w-[22px] rounded-full border-2 border-[#050505] bg-[#f6f6f3] transition-transform duration-150 after:absolute after:-inset-2.5 after:content-[''] hover:scale-105 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#050505] disabled:pointer-events-none disabled:opacity-50" />
  </SliderPrimitive.Root>
));
Slider.displayName = SliderPrimitive.Root.displayName;
