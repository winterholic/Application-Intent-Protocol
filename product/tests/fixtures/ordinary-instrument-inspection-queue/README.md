# Independent instrument inspection queue
Urgent physical inspection tasks take precedence over ordinary tasks. Within each priority, newest review time comes first; equal times have deterministic UUID ordering. Quarantined and completed rows stay in the database but are not readable queue entries, and a query scoped to one depot cannot see another depot's queue. Only a lead dispatcher may change priority.

The native regression uses both ID wire modes, generated official SDK, real PostgreSQL and directly queried stored-row ordering and values. It does not claim any original application UI/ORM behavior.
