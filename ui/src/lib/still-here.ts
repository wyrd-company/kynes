import { useEffect, useRef } from "react";

/** Whether the view is still on the page, for what comes back after the operator may have gone elsewhere. */
export function useStillHere() {
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  return here;
}
