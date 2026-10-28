import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex max-w-full items-center rounded px-1.5 py-0.5 text-[11px] font-medium leading-none wrap-anywhere",
  {
    variants: {
      variant: {
        secondary: "bg-secondary text-muted-foreground",
        destructive: "bg-production text-production-foreground",
        warning: "bg-warning text-warning-foreground",
      },
    },
    defaultVariants: { variant: "secondary" },
  },
);

function Badge({
  className,
  variant,
  ...props
}: React.ComponentProps<"span"> & VariantProps<typeof badgeVariants>) {
  return (
    <span
      data-slot="badge"
      className={cn(badgeVariants({ variant }), className)}
      {...props}
    />
  );
}

export { Badge };
