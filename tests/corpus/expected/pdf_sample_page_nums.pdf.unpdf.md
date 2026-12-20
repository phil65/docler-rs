<!-- docler:page_break {"next_page":1} -->

process engine. This diagram is useful, if you want to scope the process, get a basic understanding of the flow, and talk 

about the main steps, but not if you want to dig into the details for discussing process improvements or even software 

driven support of the process. 

# 6.2 Detailed Collaboration and Choreography

VIP customer

Get problem 

no

description

Customer has

Key account manager

Can handle

a problem

It myself?

Explain 

yes

solution

Answer received

Ask 1st level support

Handle 1st level issue

issue

1st Level Support Agent

Result?

Issue resolved

Answer

2nd level recevied issue

Ask 2nd level support

Provide feedback for account manager

Ticket received

2nd level support agent

Handle 2nd level issue

Sometimes opinion of development is needed

Unsure?

no

yes

Answer received

Ask developer

Result?

Fix in Next release

Issue resolved

Insert into product backlog

Provide feedback for 1st level support

Some issues cannot get fixed right now but should be fixed in next release

Provide 

Examine feedback for problem 2nd level 

support

Request from 

Software developer

support

## Figure 6.2: Incident Management as detailed collaboration

We can take a closer look at the ping-pong-game of account manager, support agents and software developer by 

switching from a single-pool-model to a collaboration diagram, as shown above. We can now see some more details 

about the particular processes each participant fulfills, e.g., the dialogue between the account manager and the customer 

for clarifying the customer's problem, or the fact that the 2 nd level support agent will insert a request for a feature in the 

## BPMN 2.0 by Example, Version 1.0

<!-- docler:page_break {"next_page":2} -->

product backlog, if the current release of the software product cannot cover the customer's demand satisfactorily. We have also specified each task as manual, which means that we still think of the processes as completely human-driven with no process engine involved. This could hypothetically be the As-Is-state of the incident management before the introduction of a process engine. The next step could be to define whether we want to drive the complete collaboration by a process engine, or only parts of it. But before we discuss that matter, we can have a look at an other way of modeling such a ping-pong-game, the choreography diagram shown below. This diagram only shows the tasks that are dedicated to the communication between the different process participants, hiding all internal steps, e.g., the task that inserts a new entry into the product backlog. Note that the diagrams shown in Figure 6.1 and 6.2 have no formal connection between each other, whereas the Figure 6.2 and 6.3 have the exact same semantic model behind them and just provide different views on it. See also Annex A for an XML serialization of the underlying semantic model.

| problem answers |  |
| --- | --- |
| Can handle myself? | VIP customer |
| yes | Explain solution |
| issue | Key Account Manager |
| questions no Key Account Manager Key account manager | solution |

Result?

Ask 1st level support Issue resolved

1st level support agent 2nd level

issue issue 1st level support agent Unsure?

Ask 2nd level support no 2nd level support agent yes issue

2nd level support agent Ask developer Software developer

| VIP customer |  | VIP customer |
| --- | --- | --- |
| Customer Has a |  | Get problem |
| Problem |  | description |
| Key Account Manager |  | Key Account Manager |

**Figure 6.3: Incident Management as choreography**

2nd level support agent

Provide feedback for 2nd level support

Software developer

feedback

1st level support agent

Provide feedback for 1st level support

2nd level support agent

feedback

Provide feedback for account manager

1st level support agent

feedback

BPMN 2.0 by Example, Version 1.0

<!-- docler:page_break {"next_page":3} -->

# 6.3 Human-driven vs. system-driven control flows

VIP customer

Get problem no description

Customer has Key account manager Can handle a problem

myself?

Explain yes solution

Answer received

Send mail to support system

| Trouble Ticket System | Result? edit Open ticket 1st level ticket Issue 1st level support 2nd level issue received | Issue resolved |  | Send mail to account Close ticket manager |
| --- | --- | --- | --- | --- |
|  | 2nd level support | Result? Issue resolved edit 2nd level ticket Fix in Insert issue Next release into product | backlog |  |

Handle 1st Document 1st Classify ticket level issue level result

Ticket received

1st Level Support Agent

Ticket received

2nd level support agent

Handle 2nd level issue

Sometimes opinion of development is needed

Unsure?

Document 2nd no level result

yes

Ask developer

Provide 

Examine feedback for problem 2nd level 

support Request from 

Software developer support

### Figure 6.4: Incident Management with human-driven and system-driven pools

If we imagine we are realizing a project for automating the incident management process, we could now decide which 

parts of it should be actually executed in a process engine, and which parts should remain human-driven.  In this scenario 

we decided that the account manager should not be bothered with web forms or task lists, he should just send an email if 

he wants to report a customer's problem, and receive an email when the process has completed. The same idea applies for 

the software developer: Let us assume the 2 nd level support agent sits in the same room as the developers. Maybe it is 

more efficient if the support agent just walks over to the developer and talks about the issue, rather than playing some 

time consuming ping-pong-game with task assignments. Therefore, we want to keep this part of the incident management 

human driven as well: no process engine driving the collaboration between 2 nd level support and software developers. But 

BPMN 2.0 by Example, Version 1.0
