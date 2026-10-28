import { Children, isValidElement, type ReactNode } from "react";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "./ui/select";

/** Keeps inventory/form choices on the same shadcn Select. */
export function SelectField({
  children,
  value,
  onValueChange,
  id,
  hideLabel = false,
  "aria-label": label,
}: {
  children: ReactNode;
  value: string | number;
  onValueChange: (value: string) => void;
  id?: string;
  hideLabel?: boolean;
  "aria-label": string;
}) {
  const options = Children.toArray(children).filter(
    isValidElement<{ value: string; children: ReactNode }>,
  );
  const selected = options.find(
    (option) => option.props.value === String(value),
  );
  return (
    <div className="min-w-0">
      {!hideLabel && (
        <span className="mb-1 block text-xs font-medium">{label}</span>
      )}
      <Select
        value={String(value) || "__empty"}
        onValueChange={(next) => onValueChange(next === "__empty" ? "" : next)}
      >
        <SelectTrigger
          id={id}
          aria-label={label}
          className="w-full bg-background shadow-none h-8 text-xs"
        >
          <SelectValue>{selected?.props.children}</SelectValue>
        </SelectTrigger>
        <SelectContent position="popper">
          {options.map((option) => (
            <SelectItem
              key={option.props.value || "__empty"}
              value={option.props.value || "__empty"}
            >
              {option.props.children}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}
