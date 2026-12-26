# Three ways to introduce a system

For a deep system, count the services a **single request actually reaches**
separately from the size of the deployment. Follow a continuous route
through the full graph. Keep the last service in view as you move to the
next group. Reveal where another journey joins and give its caller a
reason to be there. In the [dinner rush example](../../../../docs/examples/dinner-rush.md),
three callers need road speeds but have different amounts of time to wait.
Keep all three outcomes visible when testing the apparent fix. A wide shot
provides orientation only if the viewer can find that shared service again.

Introduce the system before the proposed change. Check the sketches below against the actual example and use its service names.

## A shared database

“On a sale day shoppers search for products and check the price again before paying. Follow the top path first. Each copy of the search service keeps a pool of database connections. Now follow checkout. It opens connections to that same database.”

```text
+----------+      +-----------+           +--------------+
| Browse   | ---> | Search    | --------> | Catalog      |
+----------+      +-----------+           | database     |
+----------+      +-----------+           |              |
| Buy      | ---> | Checkout  | --------> |              |
+----------+      +-----------+           +--------------+
```

Add the database limit. Then put the pool size inside the search box. Explain the sale traffic that motivates more search capacity. When the viewer can predict what might happen to checkout, show the range. Plot the measured database usage and checkout failures for each tested replica count. Inspect the first rejected connection. Return to the same chart after changing one setting.

## Retries and cancellation

“Two clients use the same service. One gives up quickly and tries again. If the service is still handling the first call, how much room does that leave for the other client?”

Place both clients on the left. Draw the shared resource once on the right. Mark the first timeout on the caller, then show how long the service keeps the work. Compare the incoming request count to the number of attempts. Inspect the shared resource while the unrelated path is affected. Keep the original slowdown when testing the control. If retries help one client and hurt another, report both.

## A page that waits for many services

“Several parts of the page can load together. The final price has to wait until the product is known. When does the customer get a complete page?”

Show simultaneous branches emerging from one box. Give an ordered branch its own second arrow. A join means the caller waits for every required result. Put the page budget beside the caller. Compare the page percentile with the dependency percentiles for the same window and show the number of failed calls. An individual dependency can be slow on fewer than one request in a hundred while the page sees at least one slow result much more often. Calculate an independence estimate only when the draws justify it. Never add percentiles to predict the percentile of a sum.
