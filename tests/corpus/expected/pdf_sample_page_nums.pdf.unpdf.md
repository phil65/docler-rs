<!-- docler:page_break {"next_page":1} -->

process engine. This diagram is useful, if you want to scope the process, get a basic understanding of the flow, and talk about the main steps, but not if you want to dig into the details for discussing process improvements or even software driven support of the process. 

# 6.2 Detailed Collaboration and Choreography

VIP customer

Key account manager  Explain yes solution Answer received Get problem Ask 1st level no description support Customer has Can handle a problem It myself?

1st Level Support Agent  Result? Provide Handle 1st feedback for Issue level issue account resolved Answer manager issue 2nd level recevied issue Ask 2nd level support

2nd level support agent  Result? Unsure? Provide Handle 2nd Issue feedback for no level issue resolved 1st level support Ticket received yes Answer Fix in received Next release Insert into product Some issues cannot Sometimes opinion backlog Ask developer get fixed right now of development is but should be fixed needed in next release

Software developer  Provide Examine feedback for problem 2nd level support Request from support

### Figure 6.2: Incident Management as detailed collaboration

We can take a closer look at the ping-pong-game of account manager, support agents and software developer by switching from a single-pool-model to a collaboration diagram, as shown above. We can now see some more details about the particular processes each participant fulfills, e.g., the dialogue between the account manager and the customer for clarifying the customer's problem, or the fact that the 2 nd level support agent will insert a request for a feature in the 

BPMN 2.0 by Example, Version 1.0

<!-- docler:page_break {"next_page":2} -->

product backlog, if the current release of the software product cannot cover the customer's demand satisfactorily. We have also specified each task as manual, which means that we still think of the processes as completely human-driven with no process engine involved. This could hypothetically be the As-Is-state of the incident management before the introduction of a process engine. The next step could be to define whether we want to drive the complete collaboration by a process engine, or only parts of it. But before we discuss that matter, we can have a look at an other way of modeling such a ping-pong-game, the choreography diagram shown below. This diagram only shows the tasks that are dedicated to the communication between the different process participants, hiding all internal steps, e.g., the task that inserts a new entry into the product backlog. Note that the diagrams shown in Figure 6.1 and 6.2 have no formal connection between each other, whereas the Figure 6.2 and 6.3 have the exact same semantic model behind them and just provide different views on it. See also Annex A for an XML serialization of the underlying semantic model.

| problem answers |  |
| --- | --- |
| Can handle myself? | VIP customer |
| yes | Explain solution |
| issue | Key Account Manager |
| questions no Key Account Manager Key account manager | solution |

| VIP customer |  | VIP customer |
| --- | --- | --- |
| Customer Has a |  | Get problem |
| Problem |  | description |
| Key Account Manager |  | Key Account Manager |

Result?

Provide feedback for Ask 1st level support Issue account manager resolved

1st level support agent 2nd level 1st level support agent

issue issue

feedback 1st level support agent Unsure? 1st level support agent

Provide feedback for 1st Ask 2nd level support no level support

2nd level support agent yes issue 2nd level support agent

2nd level support agent 2nd level support agent feedback

Provide feedback for 2nd Ask developer

level support

Software developer Software developer

feedback

### Figure 6.3: Incident Management as choreography

BPMN 2.0 by Example, Version 1.0

<!-- docler:page_break {"next_page":3} -->

# 6.3 Human-driven vs. system-driven control flows

VIP customer

Key account manager  Explain yes solution Answer received Get problem Send mail to no description support system Customer has Can handle a problem myself?

| Trouble Ticket System | Result? edit Open ticket 1st level ticket Issue 1st level support 2nd level issue received | Issue resolved |  | Send mail to account Close ticket manager |
| --- | --- | --- | --- | --- |
|  | 2nd level support | Result? Issue resolved edit 2nd level ticket Fix in Insert issue Next release into product | backlog |  |

1st Level Support Agent  Handle 1st Document 1st Classify ticket level issue level result Ticket received

2nd level support agent  Unsure? Handle 2nd Document 2nd no level issue level result Ticket received yes Sometimes opinion Ask developer of development is needed

Software developer  Provide Examine feedback for problem 2nd level support Request from support

### Figure 6.4: Incident Management with human-driven and system-driven pools

If we imagine we are realizing a project for automating the incident management process, we could now decide which parts of it should be actually executed in a process engine, and which parts should remain human-driven.  In this scenario we decided that the account manager should not be bothered with web forms or task lists, he should just send an email if he wants to report a customer's problem, and receive an email when the process has completed. The same idea applies for the software developer: Let us assume the 2 nd level support agent sits in the same room as the developers. Maybe it is more efficient if the support agent just walks over to the developer and talks about the issue, rather than playing some time consuming ping-pong-game with task assignments. Therefore, we want to keep this part of the incident management human driven as well: no process engine driving the collaboration between 2 nd level support and software developers. But 

BPMN 2.0 by Example, Version 1.0
